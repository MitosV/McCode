package com.mitosv.mccode.client.capture;

import com.google.gson.JsonObject;
import com.mitosv.mccode.McCode;
import java.io.File;
import java.nio.ByteBuffer;
import java.nio.IntBuffer;
import java.nio.LongBuffer;
import org.lwjgl.PointerBuffer;
import org.lwjgl.system.JNI;
import org.lwjgl.system.Library;
import org.lwjgl.system.MemoryStack;
import org.lwjgl.system.MemoryUtil;
import org.lwjgl.system.SharedLibrary;

public final class RenderDocBridge {
	private static boolean initialized;
	private static long apiTable;
	private static long setTemplateFunc;
	private static long triggerCaptureFunc;
	private static long getNumCapturesFunc;
	private static long getCaptureFunc;

	private RenderDocBridge() {
	}

	public static synchronized boolean init() {
		if (initialized) {
			return apiTable != 0;
		}
		initialized = true;

		String[] possiblePaths = {
			System.getenv("RENDERDOC_LIBRARY_PATH"),
			"renderdoc"
		};

		SharedLibrary lib = null;
		for (String path : possiblePaths) {
			if (path == null || path.isBlank()) {
				continue;
			}
			try {
				if (path.contains("/") && !new File(path).exists()) {
					continue;
				}
				lib = Library.loadNative(RenderDocBridge.class, "renderdoc", path);
				McCode.LOGGER.info("RenderDoc library loaded from: {}", path);
				break;
			} catch (Throwable ignored) {
			}
		}

		if (lib == null) {
			McCode.LOGGER.warn("RenderDoc library not found in search paths");
			return false;
		}

		long getApiFunc = lib.getFunctionAddress("RENDERDOC_GetAPI");
		if (getApiFunc == 0) {
			McCode.LOGGER.warn("RENDERDOC_GetAPI symbol not found in library");
			return false;
		}

		try (MemoryStack stack = MemoryStack.stackPush()) {
			PointerBuffer ptr = stack.mallocPointer(1);
			int res = JNI.invokePPI(10400, MemoryUtil.memAddress(ptr), getApiFunc);
			if (res != 1 || ptr.get(0) == 0) {
				McCode.LOGGER.warn("RENDERDOC_GetAPI returned non-success code: {}", res);
				return false;
			}
			apiTable = ptr.get(0);
			setTemplateFunc = MemoryUtil.memGetAddress(apiTable + 11 * 8);
			getNumCapturesFunc = MemoryUtil.memGetAddress(apiTable + 13 * 8);
			getCaptureFunc = MemoryUtil.memGetAddress(apiTable + 14 * 8);
			triggerCaptureFunc = MemoryUtil.memGetAddress(apiTable + 15 * 8);
			McCode.LOGGER.info("RenderDoc bridge initialized");
			return true;
		} catch (Throwable t) {
			McCode.LOGGER.error("Failed to initialize the RenderDoc bridge", t);
			return false;
		}
	}

	public static JsonObject capture(String templatePath) {
		if (!init()) {
			var err = new JsonObject();
			err.addProperty("error", "renderdoc_not_available");
			return err;
		}

		try (MemoryStack stack = MemoryStack.stackPush()) {
			if (templatePath != null && !templatePath.isBlank()) {
				ByteBuffer pathBuf = stack.UTF8(templatePath);
				JNI.invokePV(MemoryUtil.memAddress(pathBuf), setTemplateFunc);
			}
			int before = JNI.invokeI(getNumCapturesFunc);
			JNI.invokeV(triggerCaptureFunc);

			var res = new JsonObject();
			res.addProperty("status", "capture_triggered");
			res.addProperty("captures_before", before);
			return res;
		}
	}

	public static JsonObject getLatestCapture() {
		if (!init()) {
			var err = new JsonObject();
			err.addProperty("error", "renderdoc_not_available");
			return err;
		}

		int count = JNI.invokeI(getNumCapturesFunc);
		var res = new JsonObject();
		res.addProperty("total_captures", count);
		if (count > 0) {
			try (MemoryStack stack = MemoryStack.stackPush()) {
				ByteBuffer buf = stack.malloc(1024);
				IntBuffer len = stack.mallocInt(1);
				len.put(0, 1024);
				LongBuffer ts = stack.mallocLong(1);
				int ok = JNI.invokePPPPI((long) (count - 1), MemoryUtil.memAddress(buf), MemoryUtil.memAddress(len), MemoryUtil.memAddress(ts), getCaptureFunc);
				if (ok != 0) {
					int actualLen = len.get(0);
					var path = MemoryUtil.memUTF8(MemoryUtil.memAddress(buf), actualLen);
					res.addProperty("path", path);
					res.addProperty("timestamp", ts.get(0));
				}
			}
		}
		return res;
	}
}
