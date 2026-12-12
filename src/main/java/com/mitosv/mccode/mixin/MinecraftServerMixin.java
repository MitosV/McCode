package com.mitosv.mccode.mixin;

import com.mitosv.mccode.server.ServerBridge;
import net.minecraft.server.MinecraftServer;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

/**
 * The lifecycle hooks fabric-api would provide, done by hand: the jar must not demand anything from the project
 * it is dropped into.
 */
@Mixin(MinecraftServer.class)
public abstract class MinecraftServerMixin {
	/** After {@code createMetadata()}, the last thing {@code runServer} does before the tick loop: worlds, player manager and command dispatcher exist. */
	@Inject(
			method = "runServer",
			at = @At(
					value = "INVOKE",
					target = "Lnet/minecraft/server/MinecraftServer;createMetadata()Lnet/minecraft/server/ServerMetadata;",
					shift = At.Shift.AFTER))
	private void mccode$startBridge(CallbackInfo ci) {
		ServerBridge.start((MinecraftServer) (Object) this);
	}

	/** {@code shutdown} runs before saving and disconnecting: the bridge goes down first. */
	@Inject(method = "shutdown", at = @At("HEAD"))
	private void mccode$stopBridge(CallbackInfo ci) {
		ServerBridge.stop();
	}
}
