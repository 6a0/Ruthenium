/*
 * Original Ruthenium code, GPL-3.0-or-later.
 */
package dev.ruthenium.exporters;

import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;

import net.minecraft.ChatFormatting;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.network.chat.Component;
import net.minecraft.world.effect.MobEffect;
import net.minecraft.world.effect.MobEffectInstance;
import net.minecraft.world.entity.ai.attributes.Attribute;
import net.minecraft.world.item.DyeColor;
import net.minecraft.world.item.Item;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.TooltipFlag;
import net.minecraft.world.item.alchemy.Potion;
import net.minecraft.world.item.component.TooltipDisplay;

/**
 * What an item's tooltip reads of the game's code: how each attribute is called and
 * whether more of it is good, how each effect is called, what kind it is and which
 * attributes it changes, each potion's effects, and the lines an item's own class adds
 * to a plain stack of it (a smithing template's, a disc fragment's).
 *
 * <p>Run after {@link CreativeTabsExporter}, which binds the items' components.
 *
 * <p>Format {@code tooltip} v1, after the header:
 * <ul>
 *   <li>u32 attribute count, then per attribute in registry order: its key, its
 *       description id, u8 sentiment (0 more is good, 1 neither, 2 more is bad);</li>
 *   <li>u32 effect count, then per effect in registry order: its key, its description
 *       id, u8 category (0 beneficial, 1 harmful, 2 neutral), u32 modifier count and per
 *       modifier the attribute's registry id (u32), the modifier's id, f64 amount at
 *       amplifier 0 and u8 operation id;</li>
 *   <li>u32 potion count, then per potion in registry order: its key, u32 effect count
 *       and per effect the effect's registry id (u32), i32 duration in ticks and i32
 *       amplifier;</li>
 *   <li>u32 item count, then per item in registry order: u32 line count and each line as
 *       a u32 length and a text component in network NBT;</li>
 *   <li>u32 dye count, then per dye colour in id order: its name and the colour a
 *       firework star of it has (u32, 0xRRGGBB).</li>
 * </ul>
 */
final class TooltipExporter {
    static final String FILE = "tooltip.bin";

    private TooltipExporter() {}

    // (Item.appendHoverText is deprecated for the game's own use; it is still what a
    // tooltip calls first.)
    @SuppressWarnings("deprecation")
    static void export(Path file) throws Exception {
        HolderLookup.Provider lookup = net.minecraft.data.registries.VanillaRegistries.createWorldLookup();
        ExportWriter w = new ExportWriter("tooltip", 1);

        w.u32(BuiltInRegistries.ATTRIBUTE.size());
        int id = 0;
        for (Attribute a : BuiltInRegistries.ATTRIBUTE) {
            if (BuiltInRegistries.ATTRIBUTE.getId(a) != id++) {
                throw new IllegalStateException("attributes out of order");
            }
            w.string(BuiltInRegistries.ATTRIBUTE.getKey(a).toString());
            w.string(a.getDescriptionId());
            // What more of it is drawn in says which it is.
            ChatFormatting more = a.getStyle(true);
            w.u8(more == ChatFormatting.BLUE ? 0 : more == ChatFormatting.GRAY ? 1 : 2);
        }

        w.u32(BuiltInRegistries.MOB_EFFECT.size());
        id = 0;
        for (MobEffect e : BuiltInRegistries.MOB_EFFECT) {
            if (BuiltInRegistries.MOB_EFFECT.getId(e) != id++) {
                throw new IllegalStateException("effects out of order");
            }
            w.string(BuiltInRegistries.MOB_EFFECT.getKey(e).toString());
            w.string(e.getDescriptionId());
            w.u8(e.getCategory().ordinal());
            ExportWriter modifiers = new ExportWriter(null, 0);
            int[] count = {0};
            e.createModifiers(0, (attribute, modifier) -> {
                count[0]++;
                modifiers.u32(BuiltInRegistries.ATTRIBUTE.getId(attribute.value()));
                modifiers.string(modifier.id().toString());
                modifiers.f64(modifier.amount());
                modifiers.u8(modifier.operation().id());
            });
            w.u32(count[0]);
            w.bytes(modifiers.payload());
        }

        w.u32(BuiltInRegistries.POTION.size());
        id = 0;
        for (Potion p : BuiltInRegistries.POTION) {
            if (BuiltInRegistries.POTION.getId(p) != id++) {
                throw new IllegalStateException("potions out of order");
            }
            w.string(BuiltInRegistries.POTION.getKey(p).toString());
            List<MobEffectInstance> effects = p.getEffects();
            w.u32(effects.size());
            for (MobEffectInstance e : effects) {
                w.u32(BuiltInRegistries.MOB_EFFECT.getId(e.getEffect().value()));
                w.u32(e.getDuration());
                w.u32(e.getAmplifier());
            }
        }

        w.u32(BuiltInRegistries.ITEM.size());
        id = 0;
        for (Item item : BuiltInRegistries.ITEM) {
            if (BuiltInRegistries.ITEM.getId(item) != id++) {
                throw new IllegalStateException("items out of order");
            }
            List<Component> lines = new ArrayList<>();
            item.appendHoverText(new ItemStack(item), Item.TooltipContext.EMPTY, TooltipDisplay.DEFAULT, lines::add, TooltipFlag.NORMAL);
            w.u32(lines.size());
            for (Component line : lines) {
                CreativeTabsExporter.text(w, line, lookup);
            }
        }

        DyeColor[] dyes = DyeColor.values();
        w.u32(dyes.length);
        for (int i = 0; i < dyes.length; i++) {
            if (dyes[i].getId() != i) {
                throw new IllegalStateException("dye colours out of order");
            }
            w.string(dyes[i].getName());
            w.u32(dyes[i].getFireworkColor());
        }
        w.writeTo(file);
    }
}
