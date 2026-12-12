package com.mitosv.mccode.client.capture;

import com.google.gson.JsonObject;
import com.mitosv.mccode.bridge.BridgeException;
import java.io.IOException;
import java.util.Base64;
import net.minecraft.client.MinecraftClient;
import net.minecraft.client.texture.NativeImage;
import net.minecraft.client.util.ScreenshotRecorder;

/**
 * Reads the game framebuffer, which holds the whole image whether or not a window is on screen: that is why
 * headless means "hidden window" and not "no rendering".
 */
public final class ScreenshotService {
	/** 1280 keeps the HUD legible; a 1920x1080 capture is ~2 MB of base64 the agent reads no better for. */
	private static final int DEFAULT_MAX_WIDTH = 1280;

	private ScreenshotService() {
	}

	/**
	 * Must be called on the render thread. A {@code maxWidth} of 0 keeps the original size.
	 */
	public static JsonObject capture(MinecraftClient client, int maxWidth) {
		var framebuffer = client.getFramebuffer();
		if (framebuffer == null || framebuffer.textureWidth <= 0 || framebuffer.textureHeight <= 0) {
			throw new BridgeException("no_framebuffer", "the framebuffer is not ready yet");
		}

		int limit = maxWidth > 0 ? maxWidth : DEFAULT_MAX_WIDTH;
		var full = ScreenshotRecorder.takeScreenshot(framebuffer);
		NativeImage scaled = null;
		try {
			var output = full;
			if (full.getWidth() > limit) {
				int height = Math.max(1, (int) Math.round((double) full.getHeight() * limit / full.getWidth()));
				scaled = new NativeImage(full.getFormat(), limit, height, false);
				full.resizeSubRectTo(0, 0, full.getWidth(), full.getHeight(), scaled);
				output = scaled;
			}

			var png = output.getBytes();
			var result = new JsonObject();
			result.addProperty("format", "png");
			result.addProperty("width", output.getWidth());
			result.addProperty("height", output.getHeight());
			result.addProperty("source_width", full.getWidth());
			result.addProperty("source_height", full.getHeight());
			result.addProperty("bytes", png.length);
			result.addProperty("data", Base64.getEncoder().encodeToString(png));
			return result;
		} catch (IOException e) {
			throw new BridgeException("encode_failed", "could not encode the PNG: " + e.getMessage());
		} finally {
			// NativeImage is native memory: without close, every screenshot leaks.
			full.close();
			if (scaled != null) {
				scaled.close();
			}
		}
	}
}
