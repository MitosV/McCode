package com.mitosv.mccode;

import com.mitosv.mccode.bridge.LogTail;
import net.fabricmc.api.ModInitializer;
import net.minecraft.util.Identifier;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/** A side only starts when its port property is set, so a jar loaded by accident stays inert. */
public final class McCode implements ModInitializer {
	public static final String MOD_ID = "mccode";
	public static final Logger LOGGER = LoggerFactory.getLogger("McCode");

	public static final Integer CLIENT_PORT = McCodeConfig.port("mccode.client.port");
	public static final Integer SERVER_PORT = McCodeConfig.port("mccode.server.port");
	/** Empty means every loopback connection is accepted. */
	public static final String TOKEN = McCodeConfig.string("mccode.token", "");
	/** The GLFW window is created and renders, but is never mapped on screen. */
	public static final boolean HEADLESS = McCodeConfig.bool("mccode.headless", false);
	/** Defaults to headless: nobody sees the window, everybody hears it. */
	public static final boolean MUTE = McCodeConfig.bool("mccode.mute", HEADLESS);
	/** 0 or >= 260 means unlimited. */
	public static final int FRAMERATE_LIMIT = McCodeConfig.integer("mccode.framerate", 60);

	public static boolean clientEnabled() {
		return CLIENT_PORT != null;
	}

	public static boolean serverEnabled() {
		return SERVER_PORT != null;
	}

	/** Headless only applies while the client bridge is alive: an inert jar must not hide the window. */
	public static boolean clientHeadless() {
		return clientEnabled() && HEADLESS;
	}

	public static Identifier id(String path) {
		return Identifier.of(MOD_ID, path);
	}

	@Override
	public void onInitialize() {
		if (clientEnabled() || serverEnabled()) {
			LogTail.install();
		}
	}
}
