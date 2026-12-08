package dev.ruthenium.trace;

import com.mojang.blaze3d.platform.InputConstants;
import dev.ruthenium.trace.mixin.AbstractContainerScreenAccessor;
import dev.ruthenium.trace.mixin.KeyMappingAccessor;
import java.util.List;
import java.util.function.Function;
import net.fabricmc.fabric.api.client.gametest.v1.context.ClientGameTestContext;
import net.fabricmc.fabric.api.client.gametest.v1.context.TestServerContext;
import net.minecraft.client.KeyMapping;
import net.minecraft.client.Options;
import net.minecraft.client.gui.screens.inventory.AbstractContainerScreen;
import net.minecraft.client.gui.screens.inventory.CreativeModeInventoryScreen;
import net.minecraft.client.input.KeyEvent;
import net.minecraft.client.input.MouseButtonInfo;
import net.minecraft.world.inventory.Slot;
import net.minecraft.world.item.CreativeModeTab;
import net.minecraft.world.item.CreativeModeTabs;
import org.lwjgl.sdl.SDLKeyboard;

/**
 * Container clicks: the screens driven by the mouse and keys as a player drives them, for the
 * replay that sends the same clicks byte for byte (Stage 3's exit). Each scenario gives its items
 * once the trace records, so the slots' packets (and the menu's state id) are in the trace.
 *
 * <p>Slots are clicked at their middle, found from the open screen. Clicks on the same slot are
 * kept more than 250 ms apart unless a double click is meant: the game counts a double click by
 * the wall clock, and the trace records what it counted.
 */
public final class InventoryScenarios {
    private InventoryScenarios() {
    }

    private static final int LEFT = InputConstants.MOUSE_BUTTON_LEFT;
    private static final int RIGHT = InputConstants.MOUSE_BUTTON_RIGHT;
    private static final Function<Options, KeyMapping> INVENTORY = o -> o.keyInventory;
    private static final Function<Options, KeyMapping> DROP = o -> o.keyDrop;
    private static final Function<Options, KeyMapping> SWAP = o -> o.keySwapOffhand;
    private static final Function<Options, KeyMapping> USE = o -> o.keyUse;

    private static Function<Options, KeyMapping> hotbar(int slot) {
        return o -> o.keyHotbarSlots[slot];
    }

    private static double[] start(double x, double y, double z, double yaw, double pitch) {
        return new double[] {x, y, z, yaw, pitch};
    }

    /** Waits past a double click's 250 ms, and a tick for the server's answer. */
    private static void settle(ClientGameTestContext ctx) {
        ctx.waitTicks(2);
        try {
            Thread.sleep(300);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            throw new IllegalStateException(e);
        }
    }

    /** Moves the pointer to (x, y) in GUI units. */
    private static void point(ClientGameTestContext ctx, double x, double y) {
        double[] px = ctx.computeOnClient(mc -> new double[] {
            x * mc.getWindow().getScreenWidth() / mc.getWindow().getGuiScaledWidth(),
            y * mc.getWindow().getScreenHeight() / mc.getWindow().getGuiScaledHeight()});
        ctx.getInput().setCursorPos(px[0], px[1]);
    }

    /** The middle of the open container screen's slot {@code index}, in GUI units. */
    private static double[] slot(ClientGameTestContext ctx, int index) {
        return ctx.computeOnClient(mc -> {
            AbstractContainerScreen<?> screen = (AbstractContainerScreen<?>) mc.gui.screen();
            AbstractContainerScreenAccessor a = (AbstractContainerScreenAccessor) screen;
            Slot slot = screen.getMenu().slots.get(index);
            return new double[] {a.ruthenium$leftPos() + slot.x + 8.0, a.ruthenium$topPos() + slot.y + 8.0};
        });
    }

    /** A point left of the open container screen's window: outside it. */
    private static void pointOutside(ClientGameTestContext ctx) {
        double[] at = ctx.computeOnClient(mc -> {
            AbstractContainerScreenAccessor a = (AbstractContainerScreenAccessor) mc.gui.screen();
            return new double[] {a.ruthenium$leftPos() - 20.0, a.ruthenium$topPos() + 30.0};
        });
        point(ctx, at[0], at[1]);
    }

    private static void over(ClientGameTestContext ctx, int index) {
        double[] at = slot(ctx, index);
        point(ctx, at[0], at[1]);
    }

    /**
     * A button pressed and let go with {@code mods} (the window's modifiers): the game's own
     * entry point, as the gametest's input does it, but with the modifiers a held shift or control
     * gives (the gametest's {@code holdShift} doesn't reach a button event's modifiers).
     */
    private static void button(ClientGameTestContext ctx, int button, int mods) {
        ctx.runOnClient(mc -> {
            MouseButtonInfo info = new MouseButtonInfo(button, mods);
            mc.mouseHandler.onButton(mc.getWindow().handle(), info, 1);
            mc.mouseHandler.onButton(mc.getWindow().handle(), info, 0);
        });
    }

    /** A key pressed and let go with {@code mods}, its key code as SDL gives it. */
    private static void key(ClientGameTestContext ctx, Function<Options, KeyMapping> mapping, int mods) {
        ctx.runOnClient(mc -> {
            int scancode = ((KeyMappingAccessor) mapping.apply(mc.options)).ruthenium$key().getValue();
            KeyEvent event = new KeyEvent(scancode, SDLKeyboard.SDL_GetKeyFromScancode(scancode, (short) mods, false), mods);
            mc.keyboardHandler.keyPress(mc.getWindow().handle(), 1, event);
            mc.keyboardHandler.keyPress(mc.getWindow().handle(), 0, event);
        });
    }

    private static void click(ClientGameTestContext ctx, int index, int button) {
        over(ctx, index);
        button(ctx, button, 0);
        settle(ctx);
    }

    private static void shiftClick(ClientGameTestContext ctx, int index) {
        over(ctx, index);
        button(ctx, LEFT, InputConstants.MOD_SHIFT);
        settle(ctx);
    }

    /** Two presses at once: the second is a double click. */
    private static void doubleClick(ClientGameTestContext ctx, int index, boolean shift) {
        over(ctx, index);
        int mods = shift ? InputConstants.MOD_SHIFT : 0;
        button(ctx, LEFT, mods);
        button(ctx, LEFT, mods);
        settle(ctx);
    }

    /** A key pressed over a slot. */
    private static void keyOver(ClientGameTestContext ctx, int index, Function<Options, KeyMapping> mapping, boolean control) {
        over(ctx, index);
        key(ctx, mapping, control ? InputConstants.MOD_CONTROL : 0);
        settle(ctx);
    }

    private static void clickOutside(ClientGameTestContext ctx, int button) {
        pointOutside(ctx);
        button(ctx, button, 0);
        settle(ctx);
    }

    /** Holds {@code button} from the first slot across the others, a frame on each, and lets go. */
    private static void drag(ClientGameTestContext ctx, int button, int... slots) {
        over(ctx, slots[0]);
        ctx.getInput().holdMouse(button);
        ctx.waitTick();
        for (int i = 1; i < slots.length; i++) {
            over(ctx, slots[i]);
            ctx.waitTick();
        }
        ctx.getInput().releaseMouse(button);
        settle(ctx);
    }

    /** The wheel turned {@code y} notches (up is positive) over slot {@code index}, a frame after the pointer got there. */
    private static void scrollOver(ClientGameTestContext ctx, int index, double y) {
        over(ctx, index);
        ctx.waitTick();
        ctx.runOnClient(mc -> mc.mouseHandler.onScroll(mc.getWindow().handle(), 0.0, y));
        settle(ctx);
    }

    private static void escape(ClientGameTestContext ctx) {
        ctx.getInput().pressKey(InputConstants.KEY_ESCAPE);
        settle(ctx);
    }

    private static void use(ClientGameTestContext ctx) {
        ctx.getInput().pressKey(USE);
        ctx.waitTicks(5);
    }

    /**
     * The clicks every screen has, on a menu whose player inventory starts at {@code inv} (27
     * slots, then the hotbar's 9): the items {@link #give} gave are at known places there.
     */
    private static void commonClicks(ClientGameTestContext ctx, int inv) {
        int hot = inv + 27;
        // Picking up and putting down, halves and ones.
        click(ctx, hot, LEFT);
        click(ctx, inv + 11, LEFT);
        click(ctx, inv + 11, RIGHT);
        click(ctx, inv + 12, RIGHT);
        click(ctx, inv + 13, RIGHT);
        click(ctx, inv + 12, LEFT);
        // Swapping the carried stack for another, and back to an empty slot.
        click(ctx, hot + 1, LEFT);
        click(ctx, inv + 11, LEFT);
        click(ctx, hot + 1, LEFT);
        // Number keys and the off hand's key over slots; Q and ctrl+Q.
        keyOver(ctx, inv, hotbar(5), false);
        keyOver(ctx, hot + 5, hotbar(0), false);
        keyOver(ctx, inv + 18, SWAP, false);
        keyOver(ctx, inv + 5, DROP, false);
        keyOver(ctx, inv + 5, DROP, true);
        // Thrown out of the window: one, then the rest.
        click(ctx, inv + 9, LEFT);
        clickOutside(ctx, RIGHT);
        clickOutside(ctx, LEFT);
        // Spread by dragging: left (evenly), right (one each), and a drag over one slot.
        click(ctx, inv + 10, LEFT);
        drag(ctx, LEFT, inv + 19, inv + 20, inv + 21);
        drag(ctx, RIGHT, inv + 22, inv + 23);
        drag(ctx, LEFT, inv + 24);
        click(ctx, inv + 10, LEFT);
        // Gathering: a double click with the stack in hand, and shift-double-click moving all
        // of a kind.
        click(ctx, inv + 2, LEFT);
        doubleClick(ctx, inv + 2, false);
        click(ctx, inv + 2, LEFT);
        doubleClick(ctx, inv + 2, true);
        // Shift-clicks both ways.
        shiftClick(ctx, hot + 2);
        shiftClick(ctx, hot + 3);
        shiftClick(ctx, inv + 1);
    }

    /** A creative tab: the first of the given type, or of the top row's first column. */
    private static CreativeModeTab tab(CreativeModeTab.Type type) {
        return CreativeModeTabs.allTabs().stream()
                .filter(t -> t.getType() == type
                        && (type != CreativeModeTab.Type.CATEGORY || t.row() == CreativeModeTab.Row.TOP && t.column() == 0))
                .findFirst().orElseThrow();
    }

    /** Clicks a creative tab's middle (`getTabX`, `getTabY`: 26 by 32 from there). */
    private static void clickTab(ClientGameTestContext ctx, CreativeModeTab tab) {
        double[] at = ctx.computeOnClient(mc -> {
            CreativeModeInventoryScreen screen = (CreativeModeInventoryScreen) mc.gui.screen();
            AbstractContainerScreenAccessor a = (AbstractContainerScreenAccessor) screen;
            int x = (int) invoke(screen, "getTabX", tab);
            int y = (int) invoke(screen, "getTabY", tab);
            return new double[] {a.ruthenium$leftPos() + x + 13.0, a.ruthenium$topPos() + y + 16.0};
        });
        point(ctx, at[0], at[1]);
        button(ctx, LEFT, 0);
        settle(ctx);
    }

    private static Object invoke(CreativeModeInventoryScreen screen, String name, CreativeModeTab tab) {
        try {
            java.lang.reflect.Method m = CreativeModeInventoryScreen.class.getDeclaredMethod(name, CreativeModeTab.class);
            m.setAccessible(true);
            return m.invoke(screen, tab);
        } catch (ReflectiveOperationException e) {
            throw new IllegalStateException(e);
        }
    }

    /** The items the clicks use, given once the trace records. */
    private static void give(ClientGameTestContext ctx, TestServerContext server) {
        server.runCommand("item replace entity @a hotbar.0 with minecraft:stone 64");
        server.runCommand("item replace entity @a hotbar.1 with minecraft:oak_planks 16");
        server.runCommand("item replace entity @a hotbar.2 with minecraft:iron_chestplate");
        server.runCommand("item replace entity @a hotbar.3 with minecraft:diamond_sword[minecraft:enchantments={\"minecraft:sharpness\":3},minecraft:custom_name=\"Edge\"]");
        server.runCommand("item replace entity @a inventory.0 with minecraft:cobblestone 20");
        server.runCommand("item replace entity @a inventory.1 with minecraft:oak_log 9");
        server.runCommand("item replace entity @a inventory.2 with minecraft:cobblestone 7");
        server.runCommand("item replace entity @a inventory.5 with minecraft:dirt 12");
        server.runCommand("item replace entity @a inventory.9 with minecraft:sand 33");
        server.runCommand("item replace entity @a inventory.10 with minecraft:torch 7");
        server.runCommand("item replace entity @a inventory.14 with minecraft:cobblestone 40");
        server.runCommand("item replace entity @a inventory.18 with minecraft:apple 3");
        server.runCommand("item replace entity @a inventory.26 with minecraft:cobblestone 2");
        ctx.waitTicks(5);
    }

    public static final List<Scenario> ALL = List.of(
            new Scenario("inventory_clicks",
                    "The inventory screen (E): stacks picked up and put down, halved and placed one at a time, swapped; number keys, the off hand's key, Q and ctrl+Q over slots; thrown out of the window one and all; spread by left, right and one-slot drags; a double click gathering a kind and a shift-double-click moving all of it; shift-clicks between the hotbar, the inventory and the armour slots; two planks in the crafting grid and its result shift-clicked; Escape closes.",
                    List.of(), start(0.5, -60, 0.5, -90, 0), (ctx, server) -> {
                        give(ctx, server);
                        ctx.getInput().pressKey(INVENTORY);
                        ctx.waitTicks(3);
                        commonClicks(ctx, 9);
                        // The chestplate into its slot and back out.
                        shiftClick(ctx, 38);
                        shiftClick(ctx, 6);
                        // Crafting: two planks in the grid's column (the server fills the
                        // result), the sticks shift-clicked out; then a log, its planks taken by
                        // hand twice.
                        server.runCommand("item replace entity @a inventory.8 with minecraft:oak_planks 4");
                        server.runCommand("item replace entity @a inventory.17 with minecraft:oak_log 3");
                        ctx.waitTicks(3);
                        click(ctx, 17, LEFT);
                        click(ctx, 1, RIGHT);
                        click(ctx, 3, RIGHT);
                        click(ctx, 17, LEFT);
                        ctx.waitTicks(3);
                        shiftClick(ctx, 0);
                        click(ctx, 26, LEFT);
                        click(ctx, 2, RIGHT);
                        ctx.waitTicks(3);
                        click(ctx, 0, LEFT);
                        click(ctx, 0, LEFT);
                        click(ctx, 26, LEFT);
                        escape(ctx);
                        ctx.waitTicks(5);
                    }),
            new Scenario("chest_clicks",
                    "A chest with stacks in it, opened by using it: the inventory's clicks again over the chest's menu, shift-clicks between the chest and the inventory both ways, a drag across the chest and the inventory, a double click gathering from both; the inventory key closes it.",
                    List.of("setblock 2 -60 0 minecraft:chest[facing=west]{Items:[{Slot:0b,id:\"minecraft:cobblestone\",count:30},{Slot:4b,id:\"minecraft:torch\",count:16},{Slot:13b,id:\"minecraft:golden_apple\",count:2},{Slot:26b,id:\"minecraft:cobblestone\",count:5}]}"),
                    start(0.5, -60, 0.5, -90, 30), (ctx, server) -> {
                        give(ctx, server);
                        use(ctx);
                        commonClicks(ctx, 27);
                        shiftClick(ctx, 4);
                        shiftClick(ctx, 13);
                        shiftClick(ctx, 27 + 9);
                        click(ctx, 0, LEFT);
                        drag(ctx, LEFT, 1, 2, 27 + 3, 27 + 4);
                        click(ctx, 0, LEFT);
                        click(ctx, 26, LEFT);
                        doubleClick(ctx, 26, false);
                        click(ctx, 26, LEFT);
                        keyOver(ctx, 5, INVENTORY, false);
                        ctx.waitTicks(5);
                    }),
            new Scenario("furnace_clicks",
                    "A furnace, opened by using it: coal and raw iron shift-clicked into its fuel and input slots (it lights; its data comes in), the iron taken out by hand half way, the fuel shift-clicked back; Escape closes.",
                    List.of("setblock 2 -60 0 minecraft:furnace[facing=west]"),
                    start(0.5, -60, 0.5, -90, 30), (ctx, server) -> {
                        server.runCommand("item replace entity @a hotbar.0 with minecraft:coal 8");
                        server.runCommand("item replace entity @a hotbar.1 with minecraft:raw_iron 5");
                        server.runCommand("item replace entity @a inventory.0 with minecraft:oak_planks 10");
                        ctx.waitTicks(5);
                        use(ctx);
                        shiftClick(ctx, 30);
                        shiftClick(ctx, 31);
                        shiftClick(ctx, 3);
                        ctx.waitTicks(40);
                        click(ctx, 0, RIGHT);
                        click(ctx, 31, LEFT);
                        shiftClick(ctx, 1);
                        ctx.waitTicks(10);
                        escape(ctx);
                        ctx.waitTicks(5);
                    }),
            new Scenario("creative_clicks",
                    "The creative inventory (E in creative): in the building blocks tab, a stack taken from the grid into the hotbar, one taken with the right button, a shift-click and a number key over the grid, a stack picked with the middle button and thrown out of the window, Q over the grid; in the inventory tab, stacks moved, shift-clicked, spread by a drag, one destroyed in the bin slot and then the whole inventory cleared by a shift-click on it; Escape closes.",
                    List.of(), start(0.5, -60, 0.5, -90, 0), (ctx, server) -> {
                        server.runCommand("gamemode creative @a");
                        ctx.waitTicks(5);
                        server.runCommand("item replace entity @a hotbar.0 with minecraft:stone 64");
                        server.runCommand("item replace entity @a hotbar.1 with minecraft:diamond_sword[minecraft:enchantments={\"minecraft:sharpness\":2}]");
                        server.runCommand("item replace entity @a inventory.0 with minecraft:dirt 10");
                        ctx.waitTicks(5);
                        ctx.getInput().pressKey(INVENTORY);
                        ctx.waitTicks(3);
                        clickTab(ctx, tab(CreativeModeTab.Type.CATEGORY));
                        // The picker's grid is slots 0 to 44, the hotbar 45 to 53.
                        click(ctx, 0, LEFT);
                        click(ctx, 47, LEFT);
                        click(ctx, 1, RIGHT);
                        click(ctx, 48, LEFT);
                        shiftClick(ctx, 2);
                        keyOver(ctx, 3, hotbar(4), false);
                        click(ctx, 5, InputConstants.MOUSE_BUTTON_MIDDLE);
                        clickOutside(ctx, LEFT);
                        keyOver(ctx, 6, DROP, false);
                        ctx.waitTicks(5);
                        clickTab(ctx, tab(CreativeModeTab.Type.INVENTORY));
                        // The inventory tab: the inventory menu's slots, then the bin (46).
                        click(ctx, 36, LEFT);
                        click(ctx, 20, LEFT);
                        shiftClick(ctx, 9);
                        click(ctx, 20, LEFT);
                        drag(ctx, LEFT, 21, 22, 23);
                        click(ctx, 37, LEFT);
                        click(ctx, 46, LEFT);
                        over(ctx, 46);
                        button(ctx, LEFT, InputConstants.MOD_SHIFT);
                        settle(ctx);
                        escape(ctx);
                        server.runCommand("gamemode survival @a");
                        ctx.waitTicks(5);
                    }),
            new Scenario("bundle_clicks",
                    "Bundles in the inventory screen: an empty one carried over stone (all in), dirt (as much as fits), the dirt again and a shulker box (both refused), then right-clicked on an empty slot (one stack out) and on dirt (swapped); the bundle in a slot given the carried dirt and right-clicked with nothing carried (one stack onto the cursor); a filled one's stacks picked with the wheel up and down, the pick taken out with a right click, let go by moving away, by a shift-click and by a number key; Escape over a picked bundle closes.",
                    List.of(), start(0.5, -60, 0.5, -90, 0), (ctx, server) -> {
                        server.runCommand("item replace entity @a hotbar.0 with minecraft:bundle");
                        server.runCommand("item replace entity @a hotbar.1 with minecraft:red_bundle[minecraft:bundle_contents=[{id:\"minecraft:dirt\",count:10},{id:\"minecraft:sand\",count:5},{id:\"minecraft:apple\",count:2}]]");
                        server.runCommand("item replace entity @a hotbar.2 with minecraft:bundle[minecraft:bundle_contents=[{id:\"minecraft:cobblestone\",count:3},{id:\"minecraft:torch\",count:4}]]");
                        server.runCommand("item replace entity @a inventory.0 with minecraft:stone 40");
                        server.runCommand("item replace entity @a inventory.1 with minecraft:dirt 64");
                        server.runCommand("item replace entity @a inventory.2 with minecraft:ender_pearl 3");
                        server.runCommand("item replace entity @a inventory.4 with minecraft:shulker_box");
                        ctx.waitTicks(5);
                        ctx.getInput().pressKey(INVENTORY);
                        ctx.waitTicks(3);
                        // The empty bundle carried: stone in, dirt as far as it fits, refused.
                        click(ctx, 36, LEFT);
                        click(ctx, 9, LEFT);
                        click(ctx, 10, LEFT);
                        click(ctx, 10, LEFT);
                        click(ctx, 13, LEFT);
                        // One stack out into an empty slot; on the dirt it is swapped.
                        click(ctx, 14, RIGHT);
                        click(ctx, 14, RIGHT);
                        // The bundle in a slot takes the carried dirt, gives a stack back.
                        click(ctx, 14, LEFT);
                        click(ctx, 14, RIGHT);
                        click(ctx, 15, LEFT);
                        // The pearls go into it.
                        click(ctx, 11, LEFT);
                        click(ctx, 14, LEFT);
                        // The wheel over the filled bundle: up (the last), up, the pick out.
                        scrollOver(ctx, 37, 1.0);
                        scrollOver(ctx, 37, 1.0);
                        click(ctx, 37, RIGHT);
                        click(ctx, 16, LEFT);
                        // Down, then away (let go).
                        scrollOver(ctx, 37, -1.0);
                        over(ctx, 17);
                        ctx.waitTicks(2);
                        // Half notches, then a shift-click lets go before it moves.
                        scrollOver(ctx, 38, 0.5);
                        scrollOver(ctx, 38, 0.5);
                        shiftClick(ctx, 38);
                        // A number key's swap lets go too.
                        scrollOver(ctx, 37, -1.0);
                        keyOver(ctx, 37, hotbar(4), false);
                        // Escape over a bundle with a pick.
                        scrollOver(ctx, 40, 1.0);
                        escape(ctx);
                        ctx.waitTicks(5);
                    }));
}
