package dev.ruthenium.trace.mixin;

import dev.ruthenium.trace.Recorder;
import net.minecraft.client.MouseHandler;
import net.minecraft.client.gui.screens.Screen;
import net.minecraft.client.input.MouseButtonEvent;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Redirect;

/**
 * The mouse's events as a screen gets them: each is recorded (a {@code screen} record) just before
 * the screen handles it, so the packets it sends follow it in the trace.
 */
@Mixin(MouseHandler.class)
public abstract class MouseHandlerMixin {
    @Redirect(method = "onButton", at = @At(value = "INVOKE",
            target = "Lnet/minecraft/client/gui/screens/Screen;mouseClicked(Lnet/minecraft/client/input/MouseButtonEvent;Z)Z"))
    private boolean ruthenium$clicked(Screen screen, MouseButtonEvent event, boolean doubleClick) {
        Recorder.mouse("press", screen, event, doubleClick, 0.0, 0.0);
        return screen.mouseClicked(event, doubleClick);
    }

    @Redirect(method = "onButton", at = @At(value = "INVOKE",
            target = "Lnet/minecraft/client/gui/screens/Screen;mouseReleased(Lnet/minecraft/client/input/MouseButtonEvent;)Z"))
    private boolean ruthenium$released(Screen screen, MouseButtonEvent event) {
        Recorder.mouse("release", screen, event, false, 0.0, 0.0);
        return screen.mouseReleased(event);
    }

    @Redirect(method = "handleAccumulatedMovement", at = @At(value = "INVOKE",
            target = "Lnet/minecraft/client/gui/screens/Screen;mouseDragged(Lnet/minecraft/client/input/MouseButtonEvent;DD)Z"))
    private boolean ruthenium$dragged(Screen screen, MouseButtonEvent event, double dx, double dy) {
        Recorder.mouse("drag", screen, event, false, dx, dy);
        return screen.mouseDragged(event, dx, dy);
    }

    @Redirect(method = "onScroll", at = @At(value = "INVOKE",
            target = "Lnet/minecraft/client/gui/screens/Screen;mouseScrolled(DDDD)Z"))
    private boolean ruthenium$scrolled(Screen screen, double x, double y, double scrollX, double scrollY) {
        Recorder.scroll(screen, x, y, scrollX, scrollY);
        return screen.mouseScrolled(x, y, scrollX, scrollY);
    }
}
