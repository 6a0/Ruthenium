package dev.ruthenium.trace.mixin;

import net.minecraft.client.gui.screens.inventory.AbstractContainerScreen;
import net.minecraft.world.inventory.Slot;
import org.jspecify.annotations.Nullable;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.gen.Accessor;

/** Where a container screen's window is, and the slot under the pointer. */
@Mixin(AbstractContainerScreen.class)
public interface AbstractContainerScreenAccessor {
    @Accessor("leftPos")
    int ruthenium$leftPos();

    @Accessor("topPos")
    int ruthenium$topPos();

    @Accessor("hoveredSlot")
    @Nullable Slot ruthenium$hoveredSlot();
}
