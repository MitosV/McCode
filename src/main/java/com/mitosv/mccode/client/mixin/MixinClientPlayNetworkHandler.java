package com.mitosv.mccode.client.mixin;

import com.mitosv.mccode.McCode;
import net.minecraft.client.network.ClientPlayNetworkHandler;
import net.minecraft.network.packet.s2c.play.GameJoinS2CPacket;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

/** Offline test servers would show the "chat messages can't be verified" toast over every screenshot. */
@Mixin(ClientPlayNetworkHandler.class)
public abstract class MixinClientPlayNetworkHandler {
	@Shadow
	private boolean displayedUnsecureChatWarning;

	@Inject(method = "onGameJoin", at = @At("HEAD"))
	private void mccode$skipUnsecureChatToast(GameJoinS2CPacket packet, CallbackInfo ci) {
		if (McCode.clientEnabled()) {
			displayedUnsecureChatWarning = true;
		}
	}
}
