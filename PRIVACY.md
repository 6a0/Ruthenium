# Privacy

Ruthenium is pre-alpha. This document describes how the client is designed to work. It will be updated before the first public release and whenever data handling changes.

## What Ruthenium does not do

- It does not collect telemetry or analytics.
- It has no Ruthenium accounts and runs no Ruthenium servers that receive player data.
- It does not sell or share data.

## What leaves your device, and why

| Destination | When | What |
|---|---|---|
| Microsoft identity (login.microsoftonline.com), Xbox Live, XSTS | Signing in | The standard OAuth sign-in flow for your Microsoft account |
| Mojang / Minecraft services (api.minecraftservices.com, sessionserver.mojang.com, api.mojang.com, and others listed in Mojang's discovery document) | Signing in, joining servers, loading skins (also of heads and players known only by their name), the server blocklist | The same requests the vanilla client makes |
| Mojang's download hosts (piston-meta.mojang.com, launchermeta.mojang.com, libraries.minecraft.net, resources.download.minecraft.net, and those their lists name) | During the first setup, for the game files and the Java runtime your launchers don't have | Plain downloads: nothing about you or your account. Like any web server, they see your IP address. |
| The servers in your server list | When the Multiplayer screen opens or is refreshed, whether you join them or not | The server list ping the vanilla client makes. Each server sees your IP address, not your account. |
| Minecraft servers you choose to join | While connected | Normal game traffic, including the client brand `ruthenium` |
| GitHub (github.com and the host it serves release files from) | Shortly after Ruthenium starts and every few hours while it is open, but not while you are on a server; only the installed release version does this | A request for the list of the newest version, and a download of that version if it is newer than yours. The request carries Ruthenium's version as its user agent and nothing about you or your account; like any web server, GitHub also sees your IP address. |
| Skin and cape texture hosts allowed by Mojang | Rendering players | Texture downloads |
| Hosts a server names for its resource packs | When you join a server that offers resource packs and you accept them (the prompt's Yes or Proceed, or the server list's Server Resource Packs set to Enabled) | A download of each pack (HTTP or HTTPS only), with the identifying headers the vanilla client sends: your Minecraft username and UUID (`X-Minecraft-Username`, `X-Minecraft-UUID`), the game version and resource pack format (`X-Minecraft-Version`, `X-Minecraft-Version-ID`, `X-Minecraft-Pack-Format`) and the user agent `Minecraft Java/26.3`. Like any web server, the host also sees your IP address. Hosts on your local network are only contacted when the server you joined is on it too. Declining (No, or the setting Disabled) downloads nothing. |

## What is stored on your device

- The Microsoft sign-in token of each account, in your operating system's credential store (Credential Manager on Windows, Keychain on macOS, Secret Service on Linux). Minecraft tokens are kept in memory only.
- The accounts you signed in with, in the data folder's `accounts.json`: each one's profile id, name, skin address and when it was last used. Nothing in it is secret.
- Settings, HUD profiles, the server list, screenshots, your play time on each server, and the game files and what is built from them, in Ruthenium's data folder.
- The last 50 commands you sent, in the data folder's `command_history.txt`, as the game keeps them: private messages and passwords sent as commands are among them.
- Crash reports, in the data folder's `crash-reports`: when Ruthenium breaks, what broke and where in its code, its version, your system and your graphics card. They are never sent anywhere.
- Skins and capes that were shown, and Mojang's list of its services' addresses, in Ruthenium's cache folder.
- Resource packs downloaded from servers, in the `server-packs` folder of Ruthenium's cache folder (`~/.cache/ruthenium` on Linux, `~/Library/Caches/Ruthenium` on macOS, `%LOCALAPPDATA%\Ruthenium\cache` on Windows), one folder per pack. They are only ever read as resource packs: nothing in them is run. Delete the folder to clear them; a server's pack is downloaded again the next time you accept it.

## What Ruthenium reads on your device

To find your installed game, Ruthenium looks in your launchers' folders for the 26.3 client jar, its libraries, its asset index and asset files, and Java runtimes the launcher downloaded. The first time it starts, it also takes over your settings (video, sound, controls, chat) from the `options.txt` in your launchers' game folders, and the server list from the official launcher's `servers.dat`. It changes neither. It does not read launcher account files, worlds or screenshots.

To remove everything, uninstall Ruthenium and choose "Delete Them" when it asks about your settings (or run `ruthenium uninstall --yes --delete-data`). By hand: sign out of your accounts, then delete the data folder and the cache folder.

## Crash reports (future)

If crash reporting is added, it will be **off by default**. Ruthenium will show you exactly what would be sent before anything is sent.

## Contact

Questions about privacy: [sixazero@outlook.com](mailto:sixazero@outlook.com).
