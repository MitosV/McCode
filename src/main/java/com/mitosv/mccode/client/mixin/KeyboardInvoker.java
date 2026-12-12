package com.mitosv.mccode.client.mixin;

import net.minecraft.client.Keyboard;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.gen.Invoker;

/** {@code onChar} is private and the only way to write text into a {@code TextFieldWidget}: the character arrives through the GLFW char callback. */
@Mixin(Keyboard.class)
public interface KeyboardInvoker {
	@Invoker("onChar")
	void mccode$onChar(long window, int codePoint, int modifiers);
}
