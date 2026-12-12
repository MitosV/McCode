package com.mitosv.mccode.client.mixin;

import com.mitosv.mccode.McCode;
import net.minecraft.client.WindowEventHandler;
import net.minecraft.client.WindowSettings;
import net.minecraft.client.util.MonitorTracker;
import net.minecraft.client.util.Window;
import org.lwjgl.glfw.GLFW;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

/**
 * Headless creates the window with {@code GLFW_VISIBLE = false}: the context and the framebuffer exist, the
 * window is never mapped. GLFW still needs a graphics server, so the launcher wraps the process in {@code xvfb-run}.
 */
@Mixin(Window.class)
public abstract class MixinWindow {
	@Inject(
			method = "<init>",
			at = @At(
					value = "INVOKE",
					target = "Lorg/lwjgl/glfw/GLFW;glfwCreateWindow(IILjava/lang/CharSequence;JJ)J",
					shift = At.Shift.BEFORE))
	private void mccode$hideWindowWhenHeadless(
			WindowEventHandler eventHandler,
			MonitorTracker monitorTracker,
			WindowSettings settings,
			String fullscreenVideoMode,
			String title,
			CallbackInfo ci) {
		if (McCode.clientHeadless()) {
			GLFW.glfwWindowHint(GLFW.GLFW_VISIBLE, GLFW.GLFW_FALSE);
			// Without this, a window manager can still reserve space or steal focus.
			GLFW.glfwWindowHint(GLFW.GLFW_FOCUS_ON_SHOW, GLFW.GLFW_FALSE);
			McCode.LOGGER.info("Headless mode: the GLFW window is created hidden");
		}
	}
}
