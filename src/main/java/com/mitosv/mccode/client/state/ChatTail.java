package com.mitosv.mccode.client.state;

import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import com.mitosv.mccode.McCode;
import java.util.ArrayDeque;
import java.util.Deque;
import java.util.function.BiConsumer;
import net.minecraft.text.Text;

/** Keeps the last chat lines, where Minecraft answers almost everything, so the agent need not read them off a screenshot. */
public final class ChatTail {
	private static final int CAPACITY = 300;

	private record Line(long timestamp, String kind, String sender, String text) {
	}

	private static final Deque<Line> BUFFER = new ArrayDeque<>(CAPACITY);
	private static BiConsumer<String, JsonObject> listener = (event, data) -> {
	};

	private ChatTail() {
	}

	public static void install(BiConsumer<String, JsonObject> sink) {
		listener = sink;
	}

	/**
	 * Called on the render thread. {@code kind} is "chat", "system" or "overlay".
	 */
	public static void record(String kind, String sender, Text text) {
		if (text == null || !McCode.clientEnabled()) {
			return;
		}
		push(kind, sender, text.getString());
	}

	public static JsonObject recent(int limit) {
		Line[] snapshot;
		synchronized (BUFFER) {
			snapshot = BUFFER.toArray(new Line[0]);
		}
		var lines = new JsonArray();
		int from = Math.max(0, snapshot.length - Math.max(1, limit));
		for (int i = from; i < snapshot.length; i++) {
			lines.add(toJson(snapshot[i]));
		}
		var result = new JsonObject();
		result.add("messages", lines);
		result.addProperty("buffered", snapshot.length);
		return result;
	}

	private static void push(String kind, String sender, String text) {
		var line = new Line(System.currentTimeMillis(), kind, sender, text);
		synchronized (BUFFER) {
			if (BUFFER.size() >= CAPACITY) {
				BUFFER.removeFirst();
			}
			BUFFER.addLast(line);
		}
		try {
			listener.accept("chat", toJson(line));
		} catch (Throwable ignored) {
			// A dropped WS client must not interrupt the chat reception of the game.
		}
	}

	private static JsonObject toJson(Line line) {
		var json = new JsonObject();
		json.addProperty("timestamp", line.timestamp());
		json.addProperty("kind", line.kind());
		json.addProperty("sender", line.sender());
		json.addProperty("text", line.text());
		return json;
	}
}
