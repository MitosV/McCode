package com.mitosv.mccode.api;

import net.minecraft.server.MinecraftServer;

/**
/**
 * Entrypoint {@code mccode:server}, called right before the bridge starts listening. Once per server start, not
 * once per process: the {@link MinecraftServer} belongs to this session.
 */
@FunctionalInterface
public interface McCodeServerOps {
	void registerServerOps(McCodeBridge bridge, MinecraftServer server);
}
