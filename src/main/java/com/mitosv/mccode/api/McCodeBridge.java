package com.mitosv.mccode.api;

import com.google.gson.JsonObject;

/**
 * Every mod gets its own view, and op names are prefixed with its mod id: no mod can shadow a bridge op.
 */
public interface McCodeBridge {
	/** "client" or "server". */
	String label();

	String modId();

	/**
	 * @param name unprefixed, snake_case, dots allowed for grouping; the final name is {@code <modId>.<name>}
	 */
	void op(String name, McCodeOp handler);

	/**
	 * Pushes an event to the connected agents; callable from any thread and never throws.
	 */
	void event(String name, JsonObject data);
}
