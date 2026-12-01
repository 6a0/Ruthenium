package dev.ruthenium.trace.mixin;

import dev.ruthenium.trace.Recorder;
import net.minecraft.client.KeyboardHandler;
import net.minecraft.client.gui.screens.Screen;
import net.minecraft.client.input.CharacterEvent;
import net.minecraft.client.input.KeyEvent;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Redirect;

/** The keyboard's events as a screen gets them, recorded just before it handles them. */
@Mixin(KeyboardHandler.class)
public abstract class KeyboardHandlerMixin {
    @Redirect(method = "keyPress", at = @At(value = "INVOKE",
            target = "Lnet/minecraft/client/gui/screens/Screen;keyPressed(Lnet/minecraft/client/input/KeyEvent;)Z"))
    private boolean ruthenium$pressed(Screen screen, KeyEvent event) {
        Recorder.key("key", screen, event);
        return screen.keyPressed(event);
    }

    @Redirect(method = "keyPress", at = @At(value = "INVOKE",
            target = "Lnet/minecraft/client/gui/screens/Screen;keyReleased(Lnet/minecraft/client/input/KeyEvent;)Z"))
    private boolean ruthenium$released(Screen screen, KeyEvent event) {
        Recorder.key("keyUp", screen, event);
        return screen.keyReleased(event);
    }

    @Redirect(method = "charTyped", at = @At(value = "INVOKE",
            target = "Lnet/minecraft/client/gui/screens/Screen;charTyped(Lnet/minecraft/client/input/CharacterEvent;)Z"))
    private boolean ruthenium$typed(Screen screen, CharacterEvent event) {
        Recorder.typed(screen, event);
        return screen.charTyped(event);
    }
}
