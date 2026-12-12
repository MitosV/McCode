package com.mitosv.mccode.client.api;

import com.mitosv.mccode.api.McCodeBridge;
import net.minecraft.client.MinecraftClient;

/**
 * Entrypoint {@code mccode:client}, called once when the client finished starting, right before the bridge listens.
 */
@FunctionalInterface
public interface McCodeClientOps {
	void registerClientOps(McCodeBridge bridge, MinecraftClient client);
}
