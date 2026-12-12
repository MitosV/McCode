package com.mitosv.mccode.bridge;

import com.google.gson.JsonElement;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.Executor;
import java.util.function.Supplier;

/**
 * No op may touch Minecraft state from the socket thread: every one is queued on the game executor and answers
 * through the future, which the bridge timeout completes when the game hangs.
 */
public final class MainThread {
	private MainThread() {
	}

	public static CompletableFuture<JsonElement> submit(Executor game, Supplier<JsonElement> body) {
		var future = new CompletableFuture<JsonElement>();
		try {
			game.execute(() -> {
				try {
					future.complete(body.get());
				} catch (Throwable t) {
					future.completeExceptionally(t);
				}
			});
		} catch (Throwable t) {
			future.completeExceptionally(t);
		}
		return future;
	}
}
