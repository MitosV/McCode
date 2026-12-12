package com.mitosv.mccode.client;

import com.mitosv.mccode.McCode;
import com.mitosv.mccode.client.state.AudioControl;
import net.fabricmc.api.ClientModInitializer;
import net.minecraft.client.MinecraftClient;

/**
 * Start, tick and stop are hooked by hand in {@code MixinMinecraftClient} instead of through fabric-api events, so
 * the jar can be dropped into any project's {@code mods/} directory without dragging dependencies along.
 */
public final class McCodeClient implements ClientModInitializer {
	@Override
	public void onInitializeClient() {
		if (McCode.clientEnabled()) {
			McCode.LOGGER.info(
					"Client bridge configured on port {} (headless={})",
					McCode.CLIENT_PORT, McCode.HEADLESS);
		}
	}

	/** Before the first frame: the client is whole (window, options, sound). */
	public static void onClientStarted(MinecraftClient client) {
		if (!McCode.clientEnabled()) {
			return;
		}
		int limit = McCode.FRAMERATE_LIMIT;
		if (limit <= 0 || limit >= 260) {
			client.getWindow().setFramerateLimit(260);
			client.getWindow().setVsync(false);
			McCode.LOGGER.info("Initial client framerate: unlimited (benchmarks)");
		} else {
			client.getWindow().setFramerateLimit(limit);
			McCode.LOGGER.info("Initial client framerate limited to {} FPS", limit);
		}
		AudioControl.applyStartupMute(client);
		ClientBridge.start();
	}

	public static void onClientTick(MinecraftClient client) {
		if (!McCode.clientEnabled()) {
			return;
		}
		ClientBridge.input().onClientTick(client);
	}

	public static void onClientStopping() {
		ClientBridge.stop();
	}
}
