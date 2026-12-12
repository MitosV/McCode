package com.mitosv.mccode.client.state;

import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import com.mitosv.mccode.bridge.BridgeException;
import com.mitosv.mccode.bridge.Json;
import java.util.Locale;
import net.minecraft.client.MinecraftClient;
import net.minecraft.client.gui.Element;
import net.minecraft.client.gui.ParentElement;
import net.minecraft.client.gui.widget.ClickableWidget;
import net.minecraft.entity.Entity;
import net.minecraft.item.ItemStack;
import net.minecraft.registry.Registries;
import net.minecraft.util.hit.BlockHitResult;
import net.minecraft.util.hit.EntityHitResult;
import net.minecraft.util.hit.HitResult;

public final class ClientStateReader {
	/** Cap on reported widgets, so a huge menu does not drown the response. */
	private static final int MAX_WIDGETS = 60;

	private ClientStateReader() {
	}

	public static JsonObject status(MinecraftClient client) {
		var status = new JsonObject();
		status.addProperty("running", client.isRunning());
		status.addProperty("loading", !client.isFinishedLoading());
		status.addProperty("fps", client.getCurrentFps());
		status.addProperty("world_loaded", client.world != null);
		status.addProperty("player_ready", client.player != null);
		status.addProperty("integrated_server", client.getServer() != null);
		status.addProperty("screen", client.currentScreen == null
				? null
				: client.currentScreen.getClass().getName());
		var window = client.getWindow();
		var size = new JsonObject();
		size.addProperty("width", window.getFramebufferWidth());
		size.addProperty("height", window.getFramebufferHeight());
		size.addProperty("scaled_width", window.getScaledWidth());
		size.addProperty("scaled_height", window.getScaledHeight());
		status.add("window", size);
		return status;
	}

	public static JsonObject player(MinecraftClient client) {
		var player = client.player;
		if (player == null) {
			throw BridgeException.noPlayer();
		}

		var state = new JsonObject();
		state.addProperty("name", player.getGameProfile().getName());
		state.addProperty("uuid", player.getUuidAsString());
		state.add("pos", Json.vec3(player.getPos()));
		state.add("block_pos", Json.blockPos(player.getBlockPos()));
		state.add("velocity", Json.vec3(player.getVelocity()));
		state.addProperty("yaw", Json.round(player.getYaw()));
		state.addProperty("pitch", Json.round(player.getPitch()));
		state.addProperty("facing", player.getHorizontalFacing().asString());
		state.addProperty("dimension", player.getWorld().getRegistryKey().getValue().toString());
		state.addProperty("health", Json.round(player.getHealth()));
		state.addProperty("max_health", Json.round(player.getMaxHealth()));
		state.addProperty("food", player.getHungerManager().getFoodLevel());
		state.addProperty("air", player.getAir());
		state.addProperty("xp_level", player.experienceLevel);
		state.addProperty("on_ground", player.isOnGround());
		state.addProperty("in_water", player.isTouchingWater());
		state.addProperty("sneaking", player.isSneaking());
		state.addProperty("sprinting", player.isSprinting());
		state.addProperty("creative", player.getAbilities().creativeMode);
		state.addProperty("flying", player.getAbilities().flying);
		state.addProperty("selected_slot", player.getInventory().selectedSlot);
		state.add("main_hand", describeStack(player.getMainHandStack()));
		state.add("off_hand", describeStack(player.getOffHandStack()));

		var hotbar = new JsonArray();
		for (int slot = 0; slot < 9; slot++) {
			hotbar.add(describeStack(player.getInventory().getStack(slot)));
		}
		state.add("hotbar", hotbar);
		state.add("looking_at", describeTarget(client));
		return state;
	}

	public static JsonObject world(MinecraftClient client) {
		if (client.world == null) {
			throw BridgeException.noWorld();
		}
		var world = new JsonObject();
		world.addProperty("dimension", client.world.getRegistryKey().getValue().toString());
		world.addProperty("time_of_day", client.world.getTimeOfDay() % 24000L);
		world.addProperty("raining", client.world.isRaining());
		world.addProperty("thundering", client.world.isThundering());
		world.addProperty("difficulty", client.world.getDifficulty().getName());
		world.addProperty("entity_count", client.world.getRegularEntityCount());
		world.addProperty("players_online", client.world.getPlayers().size());
		return world;
	}

	/** Lets the agent click a widget by its label instead of guessing coordinates from an image. */
	public static JsonObject screen(MinecraftClient client) {
		var result = new JsonObject();
		var screen = client.currentScreen;
		if (screen == null) {
			result.add("screen", null);
			return result;
		}

		result.addProperty("screen", screen.getClass().getName());
		result.addProperty("title", screen.getTitle().getString());
		var widgets = new JsonArray();
		collectWidgets(screen, widgets);
		result.add("widgets", widgets);
		result.addProperty("truncated", widgets.size() >= MAX_WIDGETS);
		return result;
	}

	private static void collectWidgets(ParentElement parent, JsonArray out) {
		for (Element child : parent.children()) {
			if (out.size() >= MAX_WIDGETS) {
				return;
			}
			if (child instanceof ClickableWidget widget) {
				var entry = new JsonObject();
				entry.addProperty("type", widget.getClass().getSimpleName());
				entry.addProperty("message", widget.getMessage().getString());
				entry.addProperty("x", widget.getX());
				entry.addProperty("y", widget.getY());
				entry.addProperty("width", widget.getWidth());
				entry.addProperty("height", widget.getHeight());
				// The coordinate to pass to input.cursor.
				entry.addProperty("center_x", widget.getX() + widget.getWidth() / 2);
				entry.addProperty("center_y", widget.getY() + widget.getHeight() / 2);
				entry.addProperty("active", widget.active);
				entry.addProperty("visible", widget.visible);
				entry.addProperty("focused", widget.isFocused());
				out.add(entry);
			}
			if (child instanceof ParentElement nested) {
				collectWidgets(nested, out);
			}
		}
	}

	private static JsonObject describeStack(ItemStack stack) {
		var entry = new JsonObject();
		if (stack.isEmpty()) {
			entry.addProperty("empty", true);
			return entry;
		}
		entry.addProperty("empty", false);
		entry.addProperty("item", Registries.ITEM.getId(stack.getItem()).toString());
		entry.addProperty("name", stack.getName().getString());
		entry.addProperty("count", stack.getCount());
		if (stack.isDamageable()) {
			entry.addProperty("damage", stack.getDamage());
			entry.addProperty("max_damage", stack.getMaxDamage());
		}
		return entry;
	}

	private static JsonObject describeTarget(MinecraftClient client) {
		var target = new JsonObject();
		var hit = client.crosshairTarget;
		if (hit == null || hit.getType() == HitResult.Type.MISS) {
			target.addProperty("type", "miss");
			return target;
		}

		if (hit instanceof BlockHitResult block) {
			target.addProperty("type", "block");
			target.add("pos", Json.blockPos(block.getBlockPos()));
			target.addProperty("side", block.getSide().asString());
			if (client.world != null) {
				var state = client.world.getBlockState(block.getBlockPos());
				target.addProperty("block", Registries.BLOCK.getId(state.getBlock()).toString());
				target.addProperty("state", state.toString());
			}
			return target;
		}

		if (hit instanceof EntityHitResult entityHit) {
			Entity entity = entityHit.getEntity();
			target.addProperty("type", "entity");
			target.addProperty("entity", Registries.ENTITY_TYPE.getId(entity.getType()).toString());
			target.addProperty("name", entity.getName().getString());
			target.addProperty("id", entity.getId());
			target.add("pos", Json.vec3(entity.getPos()));
			return target;
		}

		target.addProperty("type", hit.getType().name().toLowerCase(Locale.ROOT));
		return target;
	}
}
