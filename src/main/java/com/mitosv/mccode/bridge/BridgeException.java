package com.mitosv.mccode.bridge;

/** Expected failure of an op; the stable code lets the agent branch without parsing text. */
public final class BridgeException extends RuntimeException {
	private final String code;

	public BridgeException(String code, String message) {
		super(message);
		this.code = code;
	}

	public String code() {
		return code;
	}

	public static BridgeException noPlayer() {
		return new BridgeException("no_player", "there is no player in the world yet");
	}

	public static BridgeException noWorld() {
		return new BridgeException("no_world", "no world is loaded");
	}

	public static BridgeException badArgs(String message) {
		return new BridgeException("bad_args", message);
	}
}
