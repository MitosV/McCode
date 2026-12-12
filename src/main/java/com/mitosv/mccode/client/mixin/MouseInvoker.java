package com.mitosv.mccode.client.mixin;

import net.minecraft.client.Mouse;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.gen.Accessor;
import org.spongepowered.asm.mixin.gen.Invoker;

/** The real callbacks are called instead of reimplementing click routing, which desynchronizes on every version. */
@Mixin(Mouse.class)
public interface MouseInvoker {
	@Invoker("onMouseButton")
	void mccode$onMouseButton(long window, int button, int action, int mods);

	@Invoker("onMouseScroll")
	void mccode$onMouseScroll(long window, double horizontal, double vertical);

	@Accessor("x")
	void mccode$setX(double x);

	@Accessor("y")
	void mccode$setY(double y);
}
