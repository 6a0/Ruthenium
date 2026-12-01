package dev.ruthenium.trace.mixin;

import dev.ruthenium.trace.Recorder;
import net.minecraft.client.gui.Gui;
import net.minecraft.client.gui.screens.Screen;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

/** A screen set (or none): a {@code menu} record once it is in place. */
@Mixin(Gui.class)
public abstract class GuiMixin {
    @Inject(method = "setScreen", at = @At("TAIL"))
    private void ruthenium$screenSet(Screen screen, CallbackInfo ci) {
        Recorder.screenSet(((Gui) (Object) this).screen());
    }
}
