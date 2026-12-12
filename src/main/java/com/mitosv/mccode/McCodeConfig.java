package com.mitosv.mccode;

/** System properties only: the mod is injected into projects that must not be touched, so it has nowhere to write a config file. */
final class McCodeConfig {
	private McCodeConfig() {
	}

	static String string(String key, String fallback) {
		var value = System.getProperty(key);
		return value != null && !value.isBlank() ? value.trim() : fallback;
	}

	static int integer(String key, int fallback) {
		var raw = string(key, null);
		if (raw == null) {
			return fallback;
		}
		try {
			return Integer.parseInt(raw);
		} catch (NumberFormatException e) {
			// No logger yet: this runs in the static initializer of McCode.
			System.err.println("[McCode] invalid value for " + key + ": '" + raw + "', using " + fallback);
			return fallback;
		}
	}

	/** @return null when the property is unset or unusable, which leaves that bridge off */
	static Integer port(String key) {
		var raw = string(key, null);
		if (raw == null) {
			return null;
		}
		try {
			int port = Integer.parseInt(raw);
			if (port < 0 || port > 65535) {
				throw new NumberFormatException(raw);
			}
			return port;
		} catch (NumberFormatException e) {
			System.err.println("[McCode] invalid value for " + key + ": '" + raw + "', bridge disabled");
			return null;
		}
	}

	static boolean bool(String key, boolean fallback) {
		var raw = string(key, null);
		return raw == null ? fallback : Boolean.parseBoolean(raw);
	}
}
