package com.mitosv.mccode.bridge;

import com.google.gson.JsonObject;
import com.mitosv.mccode.McCode;
import com.mitosv.mccode.api.McCodeBridge;
import com.mitosv.mccode.api.McCodeOp;
import java.util.concurrent.Executor;

/**
 * Prefixes op names here rather than in the mod, so no mod can register a bare name and shadow a bridge op.
 */
public final class ModBridgeView implements McCodeBridge {
	private final BridgeServer bridge;
	private final String modId;
	private final Executor gameThread;

	public ModBridgeView(BridgeServer bridge, String modId, Executor gameThread) {
		this.bridge = bridge;
		this.modId = modId;
		this.gameThread = gameThread;
	}

	@Override
	public String label() {
		return bridge.label();
	}

	@Override
	public String modId() {
		return modId;
	}

	@Override
	public void op(String name, McCodeOp handler) {
		if (name == null || name.isBlank()) {
			throw new IllegalArgumentException("the op name cannot be empty");
		}
		var qualified = modId + "." + name.trim();
		bridge.register(qualified, args -> MainThread.submit(gameThread, () -> {
			try {
				var result = handler.apply(args);
				return result == null ? new JsonObject() : result;
			} catch (RuntimeException e) {
				throw e;
			} catch (Exception e) {
				// McCodeOp allows checked exceptions; they become unchecked here so the bridge reports them.
				throw new BridgeException("internal_error",
						e.getClass().getSimpleName() + ": " + e.getMessage());
			}
		}));
		McCode.LOGGER.info("Bridge {}: op '{}' registered by {}", bridge.label(), qualified, modId);
	}

	@Override
	public void event(String name, JsonObject data) {
		if (name == null || name.isBlank()) {
			return;
		}
		bridge.pushEvent(modId + "." + name.trim(), data == null ? new JsonObject() : data);
	}
}
