package com.mitosv.mccode.client.input;

import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import com.mitosv.mccode.bridge.BridgeException;
import com.mitosv.mccode.bridge.Json;
import com.mitosv.mccode.client.mixin.KeyboardInvoker;
import com.mitosv.mccode.client.mixin.MouseInvoker;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.CompletableFuture;
import net.minecraft.client.MinecraftClient;
import net.minecraft.client.option.KeyBinding;
import net.minecraft.client.util.InputUtil;
import net.minecraft.util.math.MathHelper;
import org.lwjgl.glfw.GLFW;

/**
 * Keys go through {@code Keyboard.onKey}, the event GLFW would deliver, so click routing is never reimplemented;
 * held keys are reasserted every tick because a closing screen resyncs keybinds against the physical keyboard.
 */
public final class InputController {
	/** {@code Long.MAX_VALUE} for a press that never expires. */
	private record Held(InputUtil.Key key, long releaseAtTick) {
	}

	private final Map<InputUtil.Key, Held> held = new LinkedHashMap<>();
	private final List<Pending> pending = new ArrayList<>();
	private long tick;

	private record Pending(long dueTick, Runnable body, CompletableFuture<Void> done) {
	}

	/** On the game thread, at the start of every client tick. */
	public void onClientTick(MinecraftClient client) {
		tick++;
		releaseExpired(client);
		reassertHeld(client);
		runDue();
	}

	public CompletableFuture<Void> waitTicks(int ticks) {
		if (ticks <= 0) {
			return CompletableFuture.completedFuture(null);
		}
		var done = new CompletableFuture<Void>();
		pending.add(new Pending(tick + ticks, () -> {
		}, done));
		return done;
	}

	/**
	 * @param name one key, or a combination joined with {@code +} ({@code f3+b}): keys go down in order and up in reverse
	 * @param action "press", "release", "tap" or "hold"
	 * @param holdTicks only for "hold": how many ticks to keep it down before releasing
	 */
	public JsonObject key(MinecraftClient client, String name, String action, int holdTicks, int mods) {
		var keys = resolveCombination(client, name);
		var allMods = mods | modifierBits(keys);
		var result = new JsonObject();
		result.addProperty("key", String.join("+", keys.stream().map(InputUtil.Key::getTranslationKey).toList()));
		result.addProperty("action", action);

		switch (action) {
			case "press" -> keys.forEach(key -> pressHeld(client, key, Long.MAX_VALUE, allMods));
			case "release" -> keys.reversed().forEach(key -> releaseHeld(client, key, allMods));
			case "tap" -> {
				keys.forEach(key -> pressHeld(client, key, Long.MAX_VALUE, allMods));
				keys.reversed().forEach(key -> releaseHeld(client, key, allMods));
			}
			case "hold" -> {
				if (holdTicks <= 0) {
					throw BridgeException.badArgs("'hold' needs hold_ticks > 0");
				}
				keys.forEach(key -> pressHeld(client, key, tick + holdTicks, allMods));
				result.addProperty("release_at_tick", tick + holdTicks);
			}
			default -> throw BridgeException.badArgs(
					"action must be press, release, tap or hold; got '" + action + "'");
		}
		return result;
	}

	/** Minecraft reads combinations (F3 + B, Ctrl, Shift) from GLFW instead of its own key events. */
	public boolean isKeyboardKeyHeld(int keyCode) {
		for (var key : held.keySet()) {
			if (key.getCategory() == InputUtil.Type.KEYSYM && key.getCode() == keyCode) {
				return true;
			}
		}
		return false;
	}

	public JsonObject releaseAll(MinecraftClient client) {
		var released = new JsonArray();
		for (Held entry : List.copyOf(held.values())) {
			released.add(entry.key().getTranslationKey());
			dispatch(client, entry.key(), GLFW.GLFW_RELEASE, 0);
		}
		held.clear();
		KeyBinding.unpressAll();
		var result = new JsonObject();
		result.add("released", released);
		return result;
	}

	public JsonObject heldKeys() {
		var keys = new JsonArray();
		held.values().forEach(entry -> keys.add(entry.key().getTranslationKey()));
		var result = new JsonObject();
		result.add("held", keys);
		result.addProperty("tick", tick);
		return result;
	}

	public JsonObject mouseButton(MinecraftClient client, String button, String action, int holdTicks) {
		var name = button.toLowerCase(Locale.ROOT);
		if (!name.equals("left") && !name.equals("right") && !name.equals("middle")) {
			throw BridgeException.badArgs("button must be left, right or middle");
		}
		// Buttons are keys for Minecraft: the whole hold machinery is reused.
		return key(client, "key.mouse." + name, action, holdTicks, 0);
	}

	public JsonObject scroll(MinecraftClient client, double vertical, double horizontal) {
		((MouseInvoker) client.mouse).mccode$onMouseScroll(
				client.getWindow().getHandle(), horizontal, vertical);
		var result = new JsonObject();
		result.addProperty("vertical", vertical);
		result.addProperty("horizontal", horizontal);
		return result;
	}

	/** Moves the cursor in scaled screen coordinates (the ones a Screen sees). */
	public JsonObject cursor(MinecraftClient client, double scaledX, double scaledY) {
		var window = client.getWindow();
		double rawX = scaledX * window.getWidth() / Math.max(1, window.getScaledWidth());
		double rawY = scaledY * window.getHeight() / Math.max(1, window.getScaledHeight());
		((MouseInvoker) client.mouse).mccode$setX(rawX);
		((MouseInvoker) client.mouse).mccode$setY(rawY);
		if (client.currentScreen != null) {
			client.currentScreen.mouseMoved(scaledX, scaledY);
		}
		var result = new JsonObject();
		result.addProperty("x", scaledX);
		result.addProperty("y", scaledY);
		return result;
	}

	/** Also overwrites {@code prevYaw}/{@code prevPitch}, so the next frame does not interpolate away from where the agent aimed. */
	public JsonObject look(MinecraftClient client, Double yaw, Double pitch, double dyaw, double dpitch) {
		var player = client.player;
		if (player == null) {
			throw BridgeException.noPlayer();
		}

		float targetYaw = (float) ((yaw != null ? yaw : player.getYaw()) + dyaw);
		float targetPitch = MathHelper.clamp((float) ((pitch != null ? pitch : player.getPitch()) + dpitch), -90.0F, 90.0F);

		player.setYaw(targetYaw);
		player.setPitch(targetPitch);
		player.prevYaw = targetYaw;
		player.prevPitch = targetPitch;
		player.setHeadYaw(targetYaw);
		player.prevHeadYaw = targetYaw;
		player.setBodyYaw(targetYaw);
		player.prevBodyYaw = targetYaw;

		var result = new JsonObject();
		result.addProperty("yaw", Json.round(targetYaw));
		result.addProperty("pitch", Json.round(targetPitch));
		return result;
	}

	/** Character by character, the way GLFW would. */
	public JsonObject type(MinecraftClient client, String text) {
		if (client.currentScreen == null) {
			throw new BridgeException("no_screen", "there is no open screen that can receive text");
		}
		long window = client.getWindow().getHandle();
		var keyboard = (KeyboardInvoker) client.keyboard;
		text.codePoints().forEach(codePoint -> keyboard.mccode$onChar(window, codePoint, 0));

		var result = new JsonObject();
		result.addProperty("typed", text.length());
		result.addProperty("screen", client.currentScreen.getClass().getSimpleName());
		return result;
	}

	private List<InputUtil.Key> resolveCombination(MinecraftClient client, String name) {
		if (name.length() < 2 || !name.contains("+")) {
			return List.of(KeyResolver.resolve(client, name));
		}
		var keys = new ArrayList<InputUtil.Key>();
		for (var part : name.split("\\+", -1)) {
			if (part.isBlank()) {
				throw BridgeException.badArgs("empty key in combination '" + name + "'");
			}
			keys.add(KeyResolver.resolve(client, part.trim()));
		}
		return keys;
	}

	private int modifierBits(List<InputUtil.Key> keys) {
		var bits = 0;
		for (var key : keys) {
			bits |= switch (key.getCode()) {
				case GLFW.GLFW_KEY_LEFT_SHIFT, GLFW.GLFW_KEY_RIGHT_SHIFT -> GLFW.GLFW_MOD_SHIFT;
				case GLFW.GLFW_KEY_LEFT_CONTROL, GLFW.GLFW_KEY_RIGHT_CONTROL -> GLFW.GLFW_MOD_CONTROL;
				case GLFW.GLFW_KEY_LEFT_ALT, GLFW.GLFW_KEY_RIGHT_ALT -> GLFW.GLFW_MOD_ALT;
				case GLFW.GLFW_KEY_LEFT_SUPER, GLFW.GLFW_KEY_RIGHT_SUPER -> GLFW.GLFW_MOD_SUPER;
				default -> 0;
			};
		}
		return bits;
	}

	private void pressHeld(MinecraftClient client, InputUtil.Key key, long releaseAtTick, int mods) {
		held.put(key, new Held(key, releaseAtTick));
		dispatch(client, key, GLFW.GLFW_PRESS, mods);
	}

	private void releaseHeld(MinecraftClient client, InputUtil.Key key, int mods) {
		held.remove(key);
		dispatch(client, key, GLFW.GLFW_RELEASE, mods);
	}

	/** Mouse buttons have their own callback in Minecraft, hence the branch. */
	private void dispatch(MinecraftClient client, InputUtil.Key key, int action, int mods) {
		long window = client.getWindow().getHandle();
		if (key.getCategory() == InputUtil.Type.MOUSE) {
			((MouseInvoker) client.mouse).mccode$onMouseButton(window, key.getCode(), action, mods);
		} else {
			client.keyboard.onKey(window, key.getCode(), 0, action, mods);
		}
	}

	private void releaseExpired(MinecraftClient client) {
		if (held.isEmpty()) {
			return;
		}
		for (Held entry : List.copyOf(held.values()).reversed()) {
			if (tick >= entry.releaseAtTick()) {
				held.remove(entry.key());
				dispatch(client, entry.key(), GLFW.GLFW_RELEASE, 0);
			}
		}
	}

	/** Only with the world in the foreground: with a screen open Minecraft disables keybinds on purpose. */
	private void reassertHeld(MinecraftClient client) {
		if (held.isEmpty() || client.currentScreen != null) {
			return;
		}
		for (Held entry : held.values()) {
			KeyBinding.setKeyPressed(entry.key(), true);
		}
	}

	private void runDue() {
		if (pending.isEmpty()) {
			return;
		}
		var iterator = pending.iterator();
		while (iterator.hasNext()) {
			var task = iterator.next();
			if (tick < task.dueTick()) {
				continue;
			}
			iterator.remove();
			try {
				task.body().run();
				task.done().complete(null);
			} catch (Throwable t) {
				task.done().completeExceptionally(t);
			}
		}
	}
}
