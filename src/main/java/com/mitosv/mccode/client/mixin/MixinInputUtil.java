package com.mitosv.mccode.client.mixin;

import com.mitosv.mccode.McCode;
import com.mitosv.mccode.client.ClientBridge;
import net.minecraft.client.util.InputUtil;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

/** Key combinations are checked against GLFW's physical key state, which simulated keys never reach. */
@Mixin(InputUtil.class)
public abstract class MixinInputUtil {
	@Inject(method = "isKeyPressed", at = @At("HEAD"), cancellable = true)
	private static void mccode$reportSimulatedKeys(long handle, int code, CallbackInfoReturnable<Boolean> cir) {
		if (McCode.clientEnabled() && ClientBridge.input().isKeyboardKeyHeld(code)) {
			cir.setReturnValue(true);
		}
	}
}
