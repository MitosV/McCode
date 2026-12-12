package com.mitosv.mccode.bridge;

import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import java.util.ArrayDeque;
import java.util.Deque;
import java.util.Locale;
import org.apache.logging.log4j.Level;
import org.apache.logging.log4j.LogManager;
import org.apache.logging.log4j.core.LogEvent;
import org.apache.logging.log4j.core.LoggerContext;
import org.apache.logging.log4j.core.appender.AbstractAppender;
import org.apache.logging.log4j.core.config.Property;

/**
 * Appender on the log4j root, so it captures the game and every loaded mod. The buffer is bounded: a noisy log
 * must not become a memory leak inside the game.
 */
public final class LogTail {
	private static final int CAPACITY = 1000;
	private static final int MAX_MESSAGE_CHARS = 4000;

	private static final Deque<Entry> BUFFER = new ArrayDeque<>(CAPACITY);
	private static boolean installed;

	private record Entry(long timestamp, String level, String logger, String message, String throwable) {
	}

	private LogTail() {
	}

	public static synchronized void install() {
		if (installed) {
			return;
		}
		installed = true;
		try {
			var context = (LoggerContext) LogManager.getContext(false);
			var appender = new TailAppender();
			appender.start();
			context.getConfiguration().getRootLogger().addAppender(appender, Level.ALL, null);
			context.updateLoggers();
		} catch (Throwable t) {
			// Without log4j-core the bridge still works; log.recent just comes back empty.
			System.err.println("[McCode] could not attach the log appender: " + t);
		}
	}

	/**
	 * @param limit how many lines to return, oldest first
	 * @param minLevel minimum level ("ERROR", "WARN", "INFO", ...); null or blank means all
	 */
	public static JsonObject recent(int limit, String minLevel) {
		var threshold = parseLevel(minLevel);
		var lines = new JsonArray();
		Entry[] snapshot;
		synchronized (BUFFER) {
			snapshot = BUFFER.toArray(new Entry[0]);
		}

		int kept = 0;
		for (int i = snapshot.length - 1; i >= 0 && kept < limit; i--) {
			var entry = snapshot[i];
			// isMoreSpecificThan is inclusive: ERROR passes an ERROR or WARN threshold.
			if (threshold != null && !Level.toLevel(entry.level(), Level.INFO).isMoreSpecificThan(threshold)) {
				continue;
			}
			var line = new JsonObject();
			line.addProperty("timestamp", entry.timestamp());
			line.addProperty("level", entry.level());
			line.addProperty("logger", entry.logger());
			line.addProperty("message", entry.message());
			if (entry.throwable() != null) {
				line.addProperty("throwable", entry.throwable());
			}
			lines.add(line);
			kept++;
		}

		var ordered = new JsonArray();
		for (int i = lines.size() - 1; i >= 0; i--) {
			ordered.add(lines.get(i));
		}

		var result = new JsonObject();
		result.add("lines", ordered);
		result.addProperty("buffered", snapshot.length);
		return result;
	}

	private static Level parseLevel(String name) {
		if (name == null || name.isBlank()) {
			return null;
		}
		return Level.getLevel(name.trim().toUpperCase(Locale.ROOT));
	}

	private static void push(Entry entry) {
		synchronized (BUFFER) {
			if (BUFFER.size() >= CAPACITY) {
				BUFFER.removeFirst();
			}
			BUFFER.addLast(entry);
		}
	}

	private static final class TailAppender extends AbstractAppender {
		private TailAppender() {
			super("McCodeTail", null, null, true, Property.EMPTY_ARRAY);
		}

		@Override
		public void append(LogEvent event) {
			var message = event.getMessage() == null ? "" : event.getMessage().getFormattedMessage();
			if (message.length() > MAX_MESSAGE_CHARS) {
				message = message.substring(0, MAX_MESSAGE_CHARS) + "... [truncated]";
			}
			String throwable = null;
			var thrown = event.getThrown();
			if (thrown != null) {
				var sb = new StringBuilder(thrown.toString());
				var trace = thrown.getStackTrace();
				for (int i = 0; i < Math.min(trace.length, 12); i++) {
					sb.append("\n\tat ").append(trace[i]);
				}
				throwable = sb.toString();
			}
			push(new Entry(
					event.getTimeMillis(),
					event.getLevel().name(),
					event.getLoggerName(),
					message,
					throwable));
		}
	}
}
