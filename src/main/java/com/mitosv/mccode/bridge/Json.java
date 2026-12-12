package com.mitosv.mccode.bridge;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import java.util.Collection;
import net.minecraft.util.math.BlockPos;
import net.minecraft.util.math.Vec3d;

public final class Json {
	private Json() {
	}

	public static String optString(JsonObject args, String key, String fallback) {
		JsonElement value = args.get(key);
		return value != null && value.isJsonPrimitive() ? value.getAsString() : fallback;
	}

	public static String requireString(JsonObject args, String key) {
		var value = optString(args, key, null);
		if (value == null || value.isBlank()) {
			throw BridgeException.badArgs("missing argument '" + key + "'");
		}
		return value;
	}

	public static int optInt(JsonObject args, String key, int fallback) {
		JsonElement value = args.get(key);
		if (value == null || !value.isJsonPrimitive()) {
			return fallback;
		}
		try {
			return value.getAsInt();
		} catch (NumberFormatException e) {
			throw BridgeException.badArgs("'" + key + "' is not an integer");
		}
	}

	public static double optDouble(JsonObject args, String key, double fallback) {
		JsonElement value = args.get(key);
		if (value == null || !value.isJsonPrimitive()) {
			return fallback;
		}
		try {
			return value.getAsDouble();
		} catch (NumberFormatException e) {
			throw BridgeException.badArgs("'" + key + "' is not a number");
		}
	}

	public static boolean optBoolean(JsonObject args, String key, boolean fallback) {
		JsonElement value = args.get(key);
		return value != null && value.isJsonPrimitive() ? value.getAsBoolean() : fallback;
	}

	public static JsonArray stringArray(Collection<String> values) {
		var array = new JsonArray();
		values.forEach(array::add);
		return array;
	}

	public static JsonObject vec3(Vec3d vec) {
		var object = new JsonObject();
		object.addProperty("x", round(vec.x));
		object.addProperty("y", round(vec.y));
		object.addProperty("z", round(vec.z));
		return object;
	}

	public static JsonObject blockPos(BlockPos pos) {
		var object = new JsonObject();
		object.addProperty("x", pos.getX());
		object.addProperty("y", pos.getY());
		object.addProperty("z", pos.getZ());
		return object;
	}

	/** Three decimals are enough for any decision the agent makes. */
	public static double round(double value) {
		return Math.round(value * 1000.0) / 1000.0;
	}
}
