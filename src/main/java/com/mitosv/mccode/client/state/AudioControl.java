package com.mitosv.mccode.client.state;

import com.google.gson.JsonObject;
import com.mitosv.mccode.McCode;
import com.mitosv.mccode.bridge.BridgeException;
import java.util.Locale;
import net.minecraft.client.MinecraftClient;
import net.minecraft.sound.SoundCategory;

/**
 * Headless starts muted: the window is not seen but the sound plays all the same. Only the in-memory value
 * changes; {@code options.write()} is never called, so the user's {@code options.txt} stays untouched.
 */
public final class AudioControl {
	private AudioControl() {
	}

	public static void applyStartupMute(MinecraftClient client) {
		if (!McCode.MUTE) {
			return;
		}
		setVolume(client, SoundCategory.MASTER, 0.0);
		McCode.LOGGER.info("Audio muted at startup (-Dmccode.mute=false to keep it audible)");
	}

	public static JsonObject set(MinecraftClient client, String category, double volume) {
		if (volume < 0.0 || volume > 1.0) {
			throw BridgeException.badArgs("volume must be between 0.0 and 1.0");
		}
		var target = resolve(category);
		setVolume(client, target, volume);

		var result = new JsonObject();
		result.addProperty("category", target.getName());
		result.addProperty("volume", volume);
		return result;
	}

	public static JsonObject read(MinecraftClient client) {
		var volumes = new JsonObject();
		for (SoundCategory category : SoundCategory.values()) {
			volumes.addProperty(category.getName(), client.options.getSoundVolume(category));
		}
		var result = new JsonObject();
		result.add("volumes", volumes);
		result.addProperty("muted_at_startup", McCode.MUTE);
		return result;
	}

	private static void setVolume(MinecraftClient client, SoundCategory category, double volume) {
		client.options.getSoundVolumeOption(category).setValue(volume);
		// The SoundManager caches the volume of playing sources; without this they keep the old volume until they end.
		client.getSoundManager().updateSoundVolume(category, (float) volume);
	}

	private static SoundCategory resolve(String category) {
		if (category == null || category.isBlank()) {
			return SoundCategory.MASTER;
		}
		var name = category.trim().toLowerCase(Locale.ROOT);
		for (SoundCategory candidate : SoundCategory.values()) {
			if (candidate.getName().equals(name) || candidate.name().toLowerCase(Locale.ROOT).equals(name)) {
				return candidate;
			}
		}
		throw BridgeException.badArgs("unknown sound category: " + category);
	}
}
