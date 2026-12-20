## Installing

**Windows (64-bit):** download `ruthenium-windows-x86_64.exe` and open it. The file is not signed yet, so Windows says "Windows protected your PC": choose **More info**, then **Run anyway**.

**macOS (11 Big Sur or newer, Apple silicon and Intel):** download `ruthenium-macos-universal.zip`, unzip it if your browser didn't, and open `Ruthenium.app`. While the app is not notarised, macOS says it can't check it for malware: choose **Done**, then open **System Settings → Privacy & Security**, choose **Open Anyway** next to Ruthenium, and confirm. (On macOS 14 and earlier, Control-click the app, choose **Open**, then **Open** again.) This is needed once.

**Linux (x86-64):** download `ruthenium-linux-x86_64.tar.gz`, unpack it and run `ruthenium`. It needs glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36 and later) and a graphics driver with Vulkan 1.2.

Ruthenium installs itself for your user, asks you to sign in with the Microsoft account that owns Minecraft: Java Edition, and brings in the game's files: from a launcher you already use, or else from Mojang. From then on it updates itself. `ruthenium uninstall` removes it again.

`ruthenium-linux-x86_64` (without `.tar.gz`), `ruthenium-macos-universal.zip` and `update-list.txt` are what installed copies fetch to update themselves. `SHA256SUMS.txt` has every file's checksum.

Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.
