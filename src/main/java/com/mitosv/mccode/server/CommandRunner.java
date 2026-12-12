package com.mitosv.mccode.server;

import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import com.mitosv.mccode.bridge.BridgeException;
import java.util.ArrayList;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.command.CommandOutput;
import net.minecraft.server.command.ServerCommandSource;
import net.minecraft.server.network.ServerPlayerEntity;
import net.minecraft.text.Text;

/** {@link ServerCommandSource#withOutput} gives the command a source that accumulates its messages, so the agent sees the real feedback instead of reading the log. */
public final class CommandRunner {
	/** Cap on captured lines, so a command loop does not take the server down. */
	private static final int MAX_CAPTURED_LINES = 500;

	private CommandRunner() {
	}

	/**
	 * @param as player whose context the command runs in, or null for the console (0,0,0 in the overworld, level 4)
	 */
	public static JsonObject run(MinecraftServer server, String command, String as) {
		if (command.isBlank()) {
			throw BridgeException.badArgs("the command is empty");
		}

		var captured = new ArrayList<String>();
		CommandOutput sink = new CommandOutput() {
			@Override
			public void sendMessage(Text message) {
				if (captured.size() < MAX_CAPTURED_LINES) {
					captured.add(message.getString());
				}
			}

			@Override
			public boolean shouldReceiveFeedback() {
				return true;
			}

			@Override
			public boolean shouldTrackOutput() {
				return true;
			}

			@Override
			public boolean shouldBroadcastConsoleToOps() {
				// Do not spam the ops with what the agent asks for.
				return false;
			}
		};

		var source = baseSource(server, as).withOutput(sink).withMaxLevel(4);

		var result = new JsonObject();
		result.addProperty("command", command);
		try {
			server.getCommandManager().executeWithPrefix(source, command);
			result.addProperty("ok", true);
		} catch (Exception e) {
			// executeWithPrefix reports almost everything to the output; this catches whatever escapes.
			result.addProperty("ok", false);
			result.addProperty("exception", e.getClass().getSimpleName() + ": " + e.getMessage());
		}

		var output = new JsonArray();
		captured.forEach(output::add);
		result.add("output", output);
		result.addProperty("truncated", captured.size() >= MAX_CAPTURED_LINES);
		return result;
	}

	private static ServerCommandSource baseSource(MinecraftServer server, String as) {
		if (as == null || as.isBlank()) {
			return server.getCommandSource();
		}
		ServerPlayerEntity player = server.getPlayerManager().getPlayer(as);
		if (player == null) {
			throw new BridgeException("no_such_player", "there is no connected player named '" + as + "'");
		}
		return player.getCommandSource();
	}
}
