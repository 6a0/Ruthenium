# Server policy: turning off Ruthenium's modules

Some of Ruthenium's modules give a small edge that a competitive server may not want. A server can turn those off for its players on the plugin channel `ruthenium:policy`, the way it can with other clients' server APIs.

A server can turn off only the modules that are the server's to decide. Modules that only show the player what the game already shows them (FPS, armour status, the chat's look) stay available everywhere. Features that Ruthenium considers unfair (freelook, minimaps, reach displays, and the like) are not implemented at all.

## The modules a server can turn off

| Id | Module | What it does |
|---|---|---|
| `zoom` | Zoom | Narrows the field of view while a key is held |
| `overlays` | Overlays | Lowers or fades the first-person fire, lowers a held shield, scales the totem's pop |
| `combo_counter` | Combo Counter | Counts the player's hits in a row that the server took, until the player is hit |
| `hit_indicator` | Hit Indicator | Marks the crosshair when the server takes the player's hit |
| `saturation` | Saturation | Shows the player's saturation on the food bar |
| `fullbright` | Fullbright | Lights the world beyond the game's brightest setting |
| `time_changer` | Time Changer | Shows the sky at a time of day of the player's choosing |
| `weather_changer` | Weather Changer | Shows clear skies, rain or a storm whatever the weather is |
| `container_preview` | Container Preview | Shows a shulker box's or other container item's slots, with what they hold, in its tooltip (the game lists the first five stacks by name) |
| `precise_ping` | Ping's Precise mode | Times the round trip to the server every tick with the game's own `ping_request` (vanilla sends it every tick while its network charts are open). Turned off, Ping shows the player list's latency instead |

The list grows as modules are added. Use `"*"` to turn off every module a server may turn off, including ones added later.

## The message

Ruthenium registers `ruthenium:policy` with `minecraft:register` at the end of the configuration phase and again when the player joins a level. It also sends the brand `ruthenium`.

The message's payload is a JSON object in UTF-8: the whole payload, with no length prefix.

```json
{"version": 1, "disable": ["zoom", "overlays"]}
```

- `version`: required, `1`. A client reads a later version's message for the fields it knows.
- `disable`: module ids to turn off, or `"*"` for all of them. Ids the client doesn't know are ignored.
- `allow`: module ids to allow, for modules that stay off until a server allows them. No module works this way yet. `disable` wins over `allow`.

Each message replaces the previous one, so `{"version": 1}` lifts every restriction. The policy starts empty on every connection, and again when the server sends the player back to the configuration phase (as a proxy does when it switches servers). A message larger than 32 KiB, or with more than 256 ids, or ids longer than 64 characters, is ignored, and so is one that isn't valid JSON. An ignored message leaves the policy as it was.

A module that is turned off stops at once, and Ruthenium Options shows "Not allowed on this server" on it. Turning it on in Ruthenium Options has no effect while the policy is in force.

## Sending it from Paper or Spigot

Send the message when the player joins. On Paper, `PlayerRegisterChannelEvent` may not fire for this channel, because Ruthenium registers it during the configuration phase, before the player exists. The channel is already listed by `getListeningPluginChannels()` by the time `PlayerJoinEvent` fires.

```java
public final class RutheniumPolicy extends JavaPlugin implements Listener {
    private static final String CHANNEL = "ruthenium:policy";
    private static final byte[] POLICY =
        "{\"version\":1,\"disable\":[\"zoom\"]}".getBytes(StandardCharsets.UTF_8);

    @Override
    public void onEnable() {
        getServer().getMessenger().registerOutgoingPluginChannel(this, CHANNEL);
        getServer().getPluginManager().registerEvents(this, this);
    }

    @EventHandler
    public void onJoin(PlayerJoinEvent event) {
        Player player = event.getPlayer();
        if (player.getListeningPluginChannels().contains(CHANNEL)) {
            player.sendPluginMessage(this, CHANNEL, POLICY);
        }
    }
}
```

To change the policy during play (for one game mode but not another), send another message; it replaces the first.

Behind a proxy, send it from the server the player is on. The client clears the policy whenever the proxy switches servers, so each server sends its own.
