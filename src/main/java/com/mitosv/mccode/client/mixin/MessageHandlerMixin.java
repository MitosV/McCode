package com.mitosv.mccode.client.mixin;

import com.mojang.authlib.GameProfile;
import com.mitosv.mccode.client.state.ChatTail;
import net.minecraft.client.network.message.MessageHandler;
import net.minecraft.network.message.MessageType;
import net.minecraft.network.message.SignedMessage;
import net.minecraft.text.Text;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

/** The three entry points of {@link MessageHandler} every line goes through before reaching the HUD. */
@Mixin(MessageHandler.class)
public abstract class MessageHandlerMixin {
	/** At HEAD, before the game filters it: a line blocked by chat security still lands in the tail. */
	@Inject(method = "onChatMessage", at = @At("HEAD"))
	private void mccode$chat(SignedMessage message, GameProfile sender, MessageType.Parameters params, CallbackInfo ci) {
		ChatTail.record("chat", sender == null ? null : sender.getName(),
				params.applyChatDecoration(message.getContent()));
	}

	@Inject(method = "onProfilelessMessage", at = @At("HEAD"))
	private void mccode$profileless(Text content, MessageType.Parameters params, CallbackInfo ci) {
		ChatTail.record("chat", null, params.applyChatDecoration(content));
	}

	/** Command results arrive here; {@code overlay} is the action bar. */
	@Inject(method = "onGameMessage", at = @At("HEAD"))
	private void mccode$game(Text message, boolean overlay, CallbackInfo ci) {
		ChatTail.record(overlay ? "overlay" : "system", null, message);
	}
}
