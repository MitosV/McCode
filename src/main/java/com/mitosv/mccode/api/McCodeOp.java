package com.mitosv.mccode.api;

import com.google.gson.JsonObject;
import com.mitosv.mccode.bridge.BridgeException;

/**
 * Runs on the game thread, so it must stay short: whatever it takes is tick time.
 * Throw {@link BridgeException} for expected failures; anything else reaches the agent as {@code internal_error}.
 */
@FunctionalInterface
public interface McCodeOp {
	JsonObject apply(JsonObject args) throws Exception;
}
