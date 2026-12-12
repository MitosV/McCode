package com.mitosv.mccode.server;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.mitosv.mccode.McCode;
import com.mitosv.mccode.api.McCodeServerOps;
import com.mitosv.mccode.bridge.BridgeException;
import com.mitosv.mccode.bridge.BridgeServer;
import com.mitosv.mccode.bridge.Json;
import com.mitosv.mccode.bridge.LogTail;
import com.mitosv.mccode.bridge.MainThread;
import com.mitosv.mccode.bridge.ModBridgeView;
import java.util.concurrent.CompletableFuture;
import java.util.function.Function;
import net.fabricmc.loader.api.FabricLoader;
import net.fabricmc.loader.api.entrypoint.EntrypointContainer;
import net.minecraft.entity.Entity;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.network.ServerPlayerEntity;
import net.minecraft.server.world.ServerWorld;

/** Own port and op set: no input and no rendering, which belong to the client bridge. */
public final class ServerBridge {
	private static volatile BridgeServer bridge;
	private static volatile MinecraftServer server;

	private ServerBridge() {
	}

	public static void start(MinecraftServer runningServer) {
		if (bridge != null || !McCode.serverEnabled()) {
			return;
		}

		server = runningServer;
		var created = new BridgeServer("server", McCode.SERVER_PORT);
		registerOps(created);
		registerModOps(created, runningServer);
		bridge = created;
		created.start();
	}

	public static void stop() {
		var current = bridge;
		bridge = null;
		server = null;
		if (current != null) {
			current.shutdown();
		}
	}

	private static void registerOps(BridgeServer target) {
		target.register("server.status", args -> onServer(s -> {
			var status = new JsonObject();
			status.addProperty("version", s.getVersion());
			status.addProperty("dedicated", s.isDedicated());
			status.addProperty("ticks", s.getTicks());
			status.addProperty("mspt", Json.round(s.getAverageTickTime()));
			status.addProperty("tps", Json.round(Math.min(20.0, 1000.0 / Math.max(1.0, s.getAverageTickTime()))));
			status.addProperty("players", s.getPlayerManager().getCurrentPlayerCount());
			status.addProperty("max_players", s.getPlayerManager().getMaxPlayerCount());
			return status;
		}));

		target.register("command.run", args -> {
			var command = Json.requireString(args, "command");
			var as = Json.optString(args, "as", null);
			return onServer(s -> CommandRunner.run(s, command, as));
		});

		target.register("players.list", args -> onServer(s -> {
			var players = new JsonArray();
			for (ServerPlayerEntity player : s.getPlayerManager().getPlayerList()) {
				var entry = new JsonObject();
				entry.addProperty("name", player.getGameProfile().getName());
				entry.addProperty("uuid", player.getUuidAsString());
				entry.addProperty("dimension", player.getWorld().getRegistryKey().getValue().toString());
				entry.add("pos", Json.vec3(player.getPos()));
				entry.addProperty("health", Json.round(player.getHealth()));
				entry.addProperty("gamemode", player.interactionManager.getGameMode().getName());
				entry.addProperty("ping", player.networkHandler.getLatency());
				players.add(entry);
			}
			var result = new JsonObject();
			result.add("players", players);
			return result;
		}));

		target.register("world.info", args -> {
			var dimension = Json.optString(args, "dimension", null);
			return onServer(s -> {
				var worlds = new JsonArray();
				for (ServerWorld world : s.getWorlds()) {
					var key = world.getRegistryKey().getValue().toString();
					if (dimension != null && !dimension.equals(key)) {
						continue;
					}
					var entry = new JsonObject();
					entry.addProperty("dimension", key);
					entry.addProperty("time", world.getTimeOfDay());
					entry.addProperty("day_time", world.getTimeOfDay() % 24000L);
					entry.addProperty("raining", world.isRaining());
					entry.addProperty("thundering", world.isThundering());
					entry.addProperty("difficulty", world.getDifficulty().getName());
					entry.addProperty("entities", countEntities(world));
					entry.addProperty("players", world.getPlayers().size());
					entry.addProperty("loaded_chunks", world.getChunkManager().getLoadedChunkCount());
					entry.add("spawn", Json.blockPos(world.getSpawnPos()));
					worlds.add(entry);
				}
				var result = new JsonObject();
				result.add("worlds", worlds);
				return result;
			});
		});

		target.register("game.quit", args -> {
			var current = server;
			if (current == null) {
				throw new BridgeException("no_server", "there is no server running");
			}
			var result = new JsonObject();
			result.addProperty("stopping", true);
			result.addProperty("dedicated", current.isDedicated());
			result.addProperty("pid", ProcessHandle.current().pid());
			// waitForShutdown=false: the agent must get its answer before the server thread takes the socket down.
			current.execute(() -> current.stop(false));
			return CompletableFuture.completedFuture(result);
		});

		target.registerDirect("log.recent", args ->
				LogTail.recent(Json.optInt(args, "limit", 100), Json.optString(args, "level", null)));
	}

	/**
	 * A mod that fails to register its ops must not keep the bridge from starting: the agent needs the bridge to
	 * find out why that mod failed.
	 */
	private static void registerModOps(BridgeServer target, MinecraftServer runningServer) {
		for (EntrypointContainer<McCodeServerOps> entry :
				FabricLoader.getInstance().getEntrypointContainers("mccode:server", McCodeServerOps.class)) {
			var modId = entry.getProvider().getMetadata().getId();
			try {
				entry.getEntrypoint().registerServerOps(
						new ModBridgeView(target, modId, runningServer), runningServer);
			} catch (Throwable t) {
				McCode.LOGGER.error("Mod '{}' failed to register its server ops", modId, t);
			}
		}
	}

	/** Capped: without it a world with thousands of entities turns world.info into a tick freeze. */
	private static int countEntities(ServerWorld world) {
		int count = 0;
		for (Entity ignored : world.iterateEntities()) {
			if (++count >= 20000) {
				break;
			}
		}
		return count;
	}

	private static CompletableFuture<JsonElement> onServer(Function<MinecraftServer, JsonObject> body) {
		var current = server;
		if (current == null) {
			throw new BridgeException("no_server", "there is no server running");
		}
		return MainThread.submit(current, () -> body.apply(current));
	}
}
