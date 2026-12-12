package com.mitosv.mccode.bridge;

import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.google.gson.JsonSyntaxException;
import com.mitosv.mccode.McCode;
import java.net.InetSocketAddress;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.Collections;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CompletionException;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;
import java.util.function.Function;
import org.java_websocket.WebSocket;
import org.java_websocket.handshake.ClientHandshake;
import org.java_websocket.server.WebSocketServer;

/**
 * Always binds to loopback. The token is optional and travels in the handshake query string
 * ({@code ws://127.0.0.1:25585/?token=...}); with no token every local connection is accepted.
 */
public final class BridgeServer extends WebSocketServer {
	/** Upper bound of an op, so the agent never hangs. */
	private static final long OP_TIMEOUT_SECONDS = 30L;

	/**
	 * Returns a future: nearly every op has to hop to the game thread and wait for its turn.
	 */
	@FunctionalInterface
	public interface Op {
		CompletableFuture<JsonElement> apply(JsonObject args) throws Exception;
	}

	private final String label;
	private final Map<String, Op> ops = new ConcurrentHashMap<>();
	private final Set<WebSocket> authorized = Collections.newSetFromMap(new ConcurrentHashMap<>());
	private volatile boolean started;

	public BridgeServer(String label, int port) {
		super(new InetSocketAddress("127.0.0.1", port));
		this.label = label;
		setReuseAddr(true);
		setConnectionLostTimeout(0);
	}

	public String label() {
		return label;
	}

	public void register(String op, Op handler) {
		ops.put(op, handler);
	}

	/** For ops that touch no game state and may run on the socket thread. */
	public void registerDirect(String op, Function<JsonObject, JsonElement> handler) {
		ops.put(op, args -> CompletableFuture.completedFuture(handler.apply(args)));
	}

	public boolean isStarted() {
		return started;
	}

	/** Pushes an event to every connected client; never throws. */
	public void pushEvent(String event, JsonObject data) {
		if (!started) {
			return;
		}
		var envelope = new JsonObject();
		envelope.addProperty("event", event);
		envelope.add("data", data);
		var payload = envelope.toString();
		for (WebSocket socket : getConnections()) {
			if (!authorized.contains(socket)) {
				continue;
			}
			try {
				socket.send(payload);
			} catch (Exception ignored) {
				// A client that dropped is no reason to break the game tick.
			}
		}
	}

	@Override
	public void onStart() {
		started = true;
		McCode.LOGGER.info("Bridge {} listening on ws://127.0.0.1:{}", label, getPort());
	}

	@Override
	public void onOpen(WebSocket conn, ClientHandshake handshake) {
		if (!McCode.TOKEN.isEmpty() && !tokenMatches(handshake.getResourceDescriptor())) {
			McCode.LOGGER.warn("Bridge {}: connection rejected, invalid token", label);
			conn.close(1008, "invalid token");
			return;
		}
		authorized.add(conn);
		var hello = new JsonObject();
		hello.addProperty("bridge", label);
		hello.addProperty("mod_version", McCode.MOD_ID);
		hello.addProperty("headless", McCode.HEADLESS);
		hello.add("ops", Json.stringArray(ops.keySet().stream().sorted().toList()));
		var envelope = new JsonObject();
		envelope.addProperty("event", "hello");
		envelope.add("data", hello);
		conn.send(envelope.toString());
	}

	@Override
	public void onClose(WebSocket conn, int code, String reason, boolean remote) {
		authorized.remove(conn);
	}

	@Override
	public void onMessage(WebSocket conn, String message) {
		if (!authorized.contains(conn)) {
			conn.close(1008, "unauthorized");
			return;
		}

		JsonObject request;
		try {
			request = JsonParser.parseString(message).getAsJsonObject();
		} catch (JsonSyntaxException | IllegalStateException e) {
			send(conn, error(null, "bad_request", "the message is not a JSON object"));
			return;
		}

		var id = Json.optString(request, "id", null);
		var op = Json.optString(request, "op", null);
		if (op == null) {
			send(conn, error(id, "bad_request", "missing field 'op'"));
			return;
		}

		var handler = ops.get(op);
		if (handler == null) {
			send(conn, error(id, "unknown_op", "unknown op: " + op));
			return;
		}

		var args = request.has("args") && request.get("args").isJsonObject()
				? request.getAsJsonObject("args")
				: new JsonObject();

		try {
			handler.apply(args)
					.orTimeout(OP_TIMEOUT_SECONDS, TimeUnit.SECONDS)
					.whenComplete((result, error) -> {
						if (error != null) {
							send(conn, error(id, codeFor(error), messageFor(error)));
						} else {
							send(conn, success(id, result));
						}
					});
		} catch (Exception e) {
			send(conn, error(id, codeFor(e), messageFor(e)));
		}
	}

	@Override
	public void onError(WebSocket conn, Exception ex) {
		// A socket error must not take down the WS server thread.
		McCode.LOGGER.warn("Bridge {}: socket error", label, ex);
	}

	/** Never throws: called from the game shutdown. */
	public void shutdown() {
		if (!started) {
			return;
		}
		started = false;
		try {
			stop(1000);
		} catch (Exception e) {
			McCode.LOGGER.warn("Bridge {}: failed to close", label, e);
		}
		authorized.clear();
	}

	private boolean tokenMatches(String resourceDescriptor) {
		if (resourceDescriptor == null) {
			return false;
		}
		int query = resourceDescriptor.indexOf('?');
		if (query < 0) {
			return false;
		}
		for (String pair : resourceDescriptor.substring(query + 1).split("&")) {
			int eq = pair.indexOf('=');
			if (eq > 0 && "token".equals(pair.substring(0, eq))) {
				// Constant-time, so the handshake cannot be used to guess the token.
				return MessageDigest.isEqual(
						McCode.TOKEN.getBytes(StandardCharsets.UTF_8),
						pair.substring(eq + 1).getBytes(StandardCharsets.UTF_8));
			}
		}
		return false;
	}

	private void send(WebSocket conn, JsonObject payload) {
		try {
			conn.send(payload.toString());
		} catch (Exception ignored) {
			// The client left while the op was running. There is nobody left to tell.
		}
	}

	private static JsonObject success(String id, JsonElement result) {
		var envelope = new JsonObject();
		envelope.addProperty("id", id);
		envelope.addProperty("ok", true);
		envelope.add("result", result == null ? new JsonObject() : result);
		return envelope;
	}

	private static JsonObject error(String id, String code, String message) {
		var detail = new JsonObject();
		detail.addProperty("code", code);
		detail.addProperty("message", message);
		var envelope = new JsonObject();
		envelope.addProperty("id", id);
		envelope.addProperty("ok", false);
		envelope.add("error", detail);
		return envelope;
	}

	private static String codeFor(Throwable error) {
		var cause = unwrap(error);
		if (cause instanceof BridgeException bridge) {
			return bridge.code();
		}
		if (cause instanceof TimeoutException) {
			return "timeout";
		}
		return "internal_error";
	}

	private static String messageFor(Throwable error) {
		var cause = unwrap(error);
		var message = cause.getMessage();
		return message == null ? cause.getClass().getSimpleName() : message;
	}

	private static Throwable unwrap(Throwable error) {
		var cause = error;
		while ((cause instanceof CompletionException || cause instanceof ExecutionException)
				&& cause.getCause() != null) {
			cause = cause.getCause();
		}
		return cause;
	}
}
