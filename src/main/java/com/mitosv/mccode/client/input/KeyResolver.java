package com.mitosv.mccode.client.input;

import com.mitosv.mccode.bridge.BridgeException;
import java.util.Locale;
import java.util.Map;
import java.util.function.Function;
import net.minecraft.client.MinecraftClient;
import net.minecraft.client.option.KeyBinding;
import net.minecraft.client.util.InputUtil;
import org.lwjgl.glfw.GLFW;

public final class KeyResolver {
	private static final Map<String, Function<MinecraftClient, KeyBinding>> ACTIONS = Map.ofEntries(
			Map.entry("forward", c -> c.options.forwardKey),
			Map.entry("back", c -> c.options.backKey),
			Map.entry("left", c -> c.options.leftKey),
			Map.entry("right", c -> c.options.rightKey),
			Map.entry("jump", c -> c.options.jumpKey),
			Map.entry("sneak", c -> c.options.sneakKey),
			Map.entry("sprint", c -> c.options.sprintKey),
			Map.entry("attack", c -> c.options.attackKey),
			Map.entry("use", c -> c.options.useKey),
			Map.entry("pick_item", c -> c.options.pickItemKey),
			Map.entry("drop", c -> c.options.dropKey),
			Map.entry("inventory", c -> c.options.inventoryKey),
			Map.entry("chat", c -> c.options.chatKey),
			Map.entry("command", c -> c.options.commandKey),
			Map.entry("playerlist", c -> c.options.playerListKey),
			Map.entry("swap_hands", c -> c.options.swapHandsKey),
			Map.entry("screenshot", c -> c.options.screenshotKey),
			Map.entry("togglePerspective", c -> c.options.togglePerspectiveKey),
			Map.entry("advancements", c -> c.options.advancementsKey),
			Map.entry("socialInteractions", c -> c.options.socialInteractionsKey));

	private KeyResolver() {
	}

	public static InputUtil.Key resolve(MinecraftClient client, String name) {
		var key = name.trim();
		if (key.isEmpty()) {
			throw BridgeException.badArgs("the key name is empty");
		}

		if (key.startsWith("hotbar.")) {
			int slot;
			try {
				slot = Integer.parseInt(key.substring("hotbar.".length()));
			} catch (NumberFormatException e) {
				throw BridgeException.badArgs("hotbar expects a number from 1 to 9: " + key);
			}
			if (slot < 1 || slot > client.options.hotbarKeys.length) {
				throw BridgeException.badArgs("hotbar slot out of range: " + slot);
			}
			return boundKeyOf(client.options.hotbarKeys[slot - 1]);
		}

		var action = ACTIONS.get(key);
		if (action != null) {
			return boundKeyOf(action.apply(client));
		}

		if (key.startsWith("key.keyboard.") || key.startsWith("key.mouse.")) {
			var parsed = InputUtil.fromTranslationKey(key);
			if (parsed == InputUtil.UNKNOWN_KEY) {
				throw BridgeException.badArgs("unknown translation key: " + key);
			}
			return parsed;
		}

		var lower = key.toLowerCase(Locale.ROOT);
		InputUtil.Key mouse = switch (lower) {
			case "mouse_left", "left_click" -> InputUtil.Type.MOUSE.createFromCode(GLFW.GLFW_MOUSE_BUTTON_LEFT);
			case "mouse_right", "right_click" -> InputUtil.Type.MOUSE.createFromCode(GLFW.GLFW_MOUSE_BUTTON_RIGHT);
			case "mouse_middle", "middle_click" -> InputUtil.Type.MOUSE.createFromCode(GLFW.GLFW_MOUSE_BUTTON_MIDDLE);
			default -> null;
		};
		if (mouse != null) {
			return mouse;
		}

		// InputUtil already knows every GLFW name ("w", "escape", "f3", "left.shift").
		var plain = InputUtil.fromTranslationKey("key.keyboard." + lower.replace('_', '.'));
		if (plain == InputUtil.UNKNOWN_KEY) {
			throw BridgeException.badArgs("unrecognized key '" + name
					+ "'. Use an action (forward, jump, inventory...), a key (w, escape, f3) "
					+ "or a translation key (key.keyboard.left.shift).");
		}
		return plain;
	}

	/**
	 * {@code getBoundKey} is not public, but the translation key of the current bind is; an empty bind falls
	 * back to the default.
	 */
	private static InputUtil.Key boundKeyOf(KeyBinding binding) {
		var current = InputUtil.fromTranslationKey(binding.getBoundKeyTranslationKey());
		return current == InputUtil.UNKNOWN_KEY ? binding.getDefaultKey() : current;
	}
}
