package com.mitosv.mccode.client.mixin;

import com.mitosv.mccode.McCode;
import com.mitosv.mccode.client.McCodeClient;
import net.minecraft.client.MinecraftClient;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

/**
 * Headless never receives focus and {@code GameRenderer.render} opens the pause menu half a second after losing
 * it, so focus is faked while headless. The lifecycle is hooked by hand: the jar must not demand fabric-api.
 */
@Mixin(MinecraftClient.class)
public abstract class MixinMinecraftClient {
	@Inject(method = "isWindowFocused", at = @At("HEAD"), cancellable = true)
	private void mccode$alwaysFocusedWhenHeadless(CallbackInfoReturnable<Boolean> cir) {
		if (McCode.clientHeadless()) {
			cir.setReturnValue(true);
		}
	}

	/** First thing after the constructor, before any frame: the client is whole (window, options, sound). */
	@Inject(method = "run", at = @At("HEAD"))
	private void mccode$started(CallbackInfo ci) {
		McCodeClient.onClientStarted((MinecraftClient) (Object) this);
	}

	@Inject(method = "tick", at = @At("HEAD"))
	private void mccode$tick(CallbackInfo ci) {
		McCodeClient.onClientTick((MinecraftClient) (Object) this);
	}

	@Inject(method = "stop", at = @At("HEAD"))
	private void mccode$stopping(CallbackInfo ci) {
		McCodeClient.onClientStopping();
	}
}
