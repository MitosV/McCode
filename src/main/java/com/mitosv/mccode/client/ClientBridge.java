package com.mitosv.mccode.client;

import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.mitosv.mccode.McCode;
import com.mitosv.mccode.bridge.BridgeException;
import com.mitosv.mccode.bridge.BridgeServer;
import com.mitosv.mccode.bridge.Json;
import com.mitosv.mccode.bridge.LogTail;
import com.mitosv.mccode.bridge.MainThread;
import com.mitosv.mccode.bridge.ModBridgeView;
import com.mitosv.mccode.client.api.McCodeClientOps;
import com.mitosv.mccode.client.capture.RenderDocBridge;
import com.mitosv.mccode.client.capture.ScreenshotService;
import com.mitosv.mccode.client.input.InputController;
import com.mitosv.mccode.client.state.AudioControl;
import com.mitosv.mccode.client.state.ChatTail;
import com.mitosv.mccode.client.state.ClientStateReader;
import java.util.concurrent.CompletableFuture;
import java.util.function.Function;
import net.fabricmc.loader.api.FabricLoader;
import net.fabricmc.loader.api.entrypoint.EntrypointContainer;
import net.minecraft.client.MinecraftClient;
import net.minecraft.client.network.ClientPlayerEntity;

/**
 * Own port and op set, so each bridge is usable without the other.
 */
public final class ClientBridge {
	/** Above it the bridge would time out anyway; a clear error beats leaving the agent hanging for 30 s. */
	private static final int MAX_WAIT_TICKS = 400;

	private static volatile BridgeServer bridge;
	private static final InputController INPUT = new InputController();

	private ClientBridge() {
	}

	public static InputController input() {
		return INPUT;
	}

	public static void start() {
		if (bridge != null || !McCode.clientEnabled()) {
			return;
		}
		var created = new BridgeServer("client", McCode.CLIENT_PORT);
		registerOps(created);
		registerModOps(created);
		bridge = created;
		ChatTail.install(created::pushEvent);
		created.start();
	}

	public static void stop() {
		var current = bridge;
		bridge = null;
		if (current != null) {
			current.shutdown();
		}
	}

	private static void registerOps(BridgeServer target) {
		target.register("client.status", args -> onClient(ClientStateReader::status));
		target.register("client.player", args -> onClient(ClientStateReader::player));
		target.register("client.world", args -> onClient(ClientStateReader::world));
		target.register("client.screen", args -> onClient(ClientStateReader::screen));

		target.register("screenshot", args -> {
			int maxWidth = Json.optInt(args, "max_width", 0);
			return onClient(client -> ScreenshotService.capture(client, maxWidth));
		});

		target.register("renderdoc.init", args -> onClient(client -> {
			boolean ok = RenderDocBridge.init();
			var res = new JsonObject();
			res.addProperty("initialized", ok);
			return res;
		}));

		target.register("renderdoc.capture", args -> {
			var template = Json.optString(args, "template", null);
			return onClient(client -> RenderDocBridge.capture(template));
		});

		target.register("renderdoc.latest", args -> onClient(client -> RenderDocBridge.getLatestCapture()));

		target.register("input.key", args -> {
			var key = Json.requireString(args, "key");
			var action = Json.optString(args, "action", "tap");
			int holdTicks = Json.optInt(args, "hold_ticks", 0);
			int mods = Json.optInt(args, "mods", 0);
			return onClient(client -> INPUT.key(client, key, action, holdTicks, mods));
		});

		target.register("input.mouse", args -> {
			var button = Json.optString(args, "button", "left");
			var action = Json.optString(args, "action", "tap");
			int holdTicks = Json.optInt(args, "hold_ticks", 0);
			return onClient(client -> INPUT.mouseButton(client, button, action, holdTicks));
		});

		target.register("input.scroll", args -> {
			double vertical = Json.optDouble(args, "vertical", 0.0);
			double horizontal = Json.optDouble(args, "horizontal", 0.0);
			return onClient(client -> INPUT.scroll(client, vertical, horizontal));
		});

		target.register("input.cursor", args -> {
			double x = Json.optDouble(args, "x", 0.0);
			double y = Json.optDouble(args, "y", 0.0);
			return onClient(client -> INPUT.cursor(client, x, y));
		});

		target.register("input.look", args -> {
			Double yaw = args.has("yaw") ? Json.optDouble(args, "yaw", 0.0) : null;
			Double pitch = args.has("pitch") ? Json.optDouble(args, "pitch", 0.0) : null;
			double dyaw = Json.optDouble(args, "dyaw", 0.0);
			double dpitch = Json.optDouble(args, "dpitch", 0.0);
			return onClient(client -> INPUT.look(client, yaw, pitch, dyaw, dpitch));
		});

		target.register("input.type", args -> {
			var text = Json.requireString(args, "text");
			return onClient(client -> INPUT.type(client, text));
		});

		target.register("input.release_all", args -> onClient(INPUT::releaseAll));
		target.register("input.held", args -> onClient(client -> INPUT.heldKeys()));

		target.register("wait.ticks", args -> {
			int ticks = Json.optInt(args, "ticks", 1);
			if (ticks > MAX_WAIT_TICKS) {
				throw BridgeException.badArgs("ticks maximum " + MAX_WAIT_TICKS + " (20 seconds)");
			}
			var client = requireClient();
			CompletableFuture<JsonElement> reply = new CompletableFuture<>();
			client.execute(() -> INPUT.waitTicks(ticks).whenComplete((ignored, error) -> {
				if (error != null) {
					reply.completeExceptionally(error);
					return;
				}
				var result = new JsonObject();
				result.addProperty("waited_ticks", ticks);
				reply.complete(result);
			}));
			return reply;
		});

		target.register("chat.send", args -> {
			var message = Json.requireString(args, "message");
			return onClient(client -> sendChat(client, message));
		});
		target.registerDirect("chat.recent", args -> ChatTail.recent(Json.optInt(args, "limit", 50)));

		target.register("window.resize", args -> {
			int width = Json.optInt(args, "width", 0);
			int height = Json.optInt(args, "height", 0);
			if (width < 320 || height < 240) {
				throw BridgeException.badArgs("width >= 320 and height >= 240");
			}
			return onClient(client -> {
				client.getWindow().setWindowedSize(width, height);
				var result = new JsonObject();
				result.addProperty("width", client.getWindow().getFramebufferWidth());
				result.addProperty("height", client.getWindow().getFramebufferHeight());
				return result;
			});
		});

		target.register("window.framerate", args -> {
			int limit = Json.optInt(args, "limit", 60);
			return onClient(client -> {
				int targetLimit = (limit <= 0 || limit >= 260) ? 260 : limit;
				client.getWindow().setFramerateLimit(targetLimit);
				if (targetLimit >= 260) {
					client.getWindow().setVsync(false);
				}
				var result = new JsonObject();
				result.addProperty("limit", client.getWindow().getFramerateLimit());
				result.addProperty("unlimited", client.getWindow().getFramerateLimit() >= 260);
				return result;
			});
		});

		target.register("screen.close", args -> onClient(client -> {
			var previous = client.currentScreen == null ? null : client.currentScreen.getClass().getName();
			client.setScreen(null);
			var result = new JsonObject();
			result.addProperty("closed", previous);
			return result;
		}));

		target.register("audio.get", args -> onClient(AudioControl::read));
		target.register("audio.set", args -> {
			var category = Json.optString(args, "category", "master");
			double volume = Json.optDouble(args, "volume", 0.0);
			return onClient(client -> AudioControl.set(client, category, volume));
		});

		target.register("game.quit", args -> {
			var client = requireClient();
			var result = new JsonObject();
			result.addProperty("stopping", true);
			result.addProperty("pid", ProcessHandle.current().pid());
			// Answer before closing: once the game is gone the socket is closed and the agent sees an error.
			client.execute(client::scheduleStop);
			return CompletableFuture.completedFuture(result);
		});

		target.registerDirect("log.recent", args ->
				LogTail.recent(Json.optInt(args, "limit", 100), Json.optString(args, "level", null)));
	}

	/**
	 * A mod that fails to register its ops must not keep the bridge from starting: the agent needs the bridge to
	 * find out why that mod failed.
	 */
	private static void registerModOps(BridgeServer target) {
		var client = requireClient();
		for (EntrypointContainer<McCodeClientOps> entry :
				FabricLoader.getInstance().getEntrypointContainers("mccode:client", McCodeClientOps.class)) {
			var modId = entry.getProvider().getMetadata().getId();
			try {
				entry.getEntrypoint().registerClientOps(new ModBridgeView(target, modId, client), client);
			} catch (Throwable t) {
				McCode.LOGGER.error("Mod '{}' failed to register its client ops", modId, t);
			}
		}
	}

	private static JsonObject sendChat(MinecraftClient client, String message) {
		ClientPlayerEntity player = client.player;
		if (player == null || player.networkHandler == null) {
			throw BridgeException.noPlayer();
		}
		boolean isCommand = message.startsWith("/");
		if (isCommand) {
			player.networkHandler.sendChatCommand(message.substring(1));
		} else {
			player.networkHandler.sendChatMessage(message);
		}
		var result = new JsonObject();
		result.addProperty("sent", message);
		result.addProperty("as_command", isCommand);
		return result;
	}

	private static CompletableFuture<JsonElement> onClient(Function<MinecraftClient, JsonObject> body) {
		var client = requireClient();
		return MainThread.submit(client, () -> body.apply(client));
	}

	private static MinecraftClient requireClient() {
		var client = MinecraftClient.getInstance();
		if (client == null) {
			throw new BridgeException("no_client", "the client is not initialized yet");
		}
		return client;
	}
}
