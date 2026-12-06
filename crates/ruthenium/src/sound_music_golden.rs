// Written by MusicOptionsGolden.java from vanilla 26.3's Options: each file, and what
// reading it sets (name, value as vanilla holds it), "!abort" where it stops.
pub(crate) const MUSIC_OPTIONS_GOLDEN: &[(&str, &[(&str, &str)])] = &[
    (
        "musicToast:\"pause\"\nmusicFrequency:\"CONSTANT\"\n",
        &[("musicToast", "pause"), ("musicFrequency", "CONSTANT")],
    ),
    (
        "musicFrequency:x\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:\"DEFAULT\"\nmusicToast:FREQUENT\nmusicToast:[1]\nmusicToast:\nmusicFrequency:CONSTANT\nmusicFrequency:\"pause\" \n",
        &[],
    ),
    (
        "version:4651\nmusicToast:CONSTANT\nmusicToast:\"CONSTANT\"\nfov:\"pause\"\nfov:\"never\nmusicToast:fast\nfov:\"pause_and_toast\"\nmusicToast:5\nmusicToast:10\nfov:261\n",
        &[],
    ),
    (
        "fov:2\nmusicToast:5\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:\"default\"\nmusicToast:\" CONSTANT\"\nfov:[a]\nmusicToast:FREQUENT\nmusicToast:FREQUENT\nmusicFrequency:'FREQUENT'\nmusicToast:4.9E-324\nmusicFrequency:\"pause\" \nmusicFrequency:null\n",
        &[],
    ),
    (
        "version:3900\nmusicFrequency:\"minimal\"\nmusicFrequency:True\nmusicToast:\"Never\"\nmusicFrequency:\"PAUSE\"\nmusicFrequency:\"never\nmusicToast:\" CONSTANT\"\nfov:fancy\nmusicToast:pause\nmusicToast:120\nmusicFrequency:\"never\"\nfov:CONSTANT\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:70\nfov:hotbar\nfov:\"DEFAULT\"\nmusicToast:'FREQUENT'\nmusicToast:5\nfov:-0\nmusicToast:0.9\nmusicToast:\"\"\nmusicToast:[\"pause\"]\nfov:\"CONSTANT\"\n",
        &[],
    ),
    (
        "version:4671\nfov:120\nmusicToast:-0\nmusicFrequency:pause_and_toast\nmusicFrequency:'0.5'\nmusicFrequency:false\nmusicToast:7\nmusicFrequency:\"DEFAULT\"\nmusicFrequency:\"CONSTANT\"\nmusicFrequency:0.25\nmusicFrequency:3\nmusicFrequency:260\nmusicToast:1e400\n",
        &[],
    ),
    (
        "musicToast:never\nmusicFrequency:\"never\"\nmusicToast:FREQUENT\nmusicToast:'FREQUENT'\nfov:DEFAULT\n",
        &[],
    ),
    (
        "version:4650\nmusicFrequency:\"frequent\"\nmusicToast:\u{a0}5\nfov:\"pause\" \nmusicFrequency:0.0\nfov:1.0\nmusicFrequency:100\nmusicFrequency:FREQUENT\nmusicToast:/*c*/0.75\nfov:\"constant\"\n",
        &[("musicFrequency", "FREQUENT")],
    ),
    (
        "version:3900\nfov:0.4375\nfov:\"hotbar\"\nmusicToast:TRUE\nmusicToast:6\nmusicFrequency:a:b\nmusicToast:true false\nmusicToast:DEFAULT\nmusicToast:\"Never\"\nfov:\"frequent\"\nmusicFrequency:120\nfov:261\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:0.0\nmusicFrequency:0.75\nfov:\"Never\"\nmusicFrequency:\"pause\" \nmusicFrequency:null\nmusicToast:-0.5\nmusicToast:\"never\"\nfov:DEFAULT\nmusicToast:261\nmusicToast:\"FREQUENT\"\nfov:FREQUENT\n",
        &[],
    ),
    (
        "musicFrequency:decreased\nmusicToast:7\nmusicFrequency:[a]\n",
        &[],
    ),
    (
        "musicToast:0.75\nmusicFrequency:10.5\nmusicToast:\"Never\"\nmusicToast:\"frequent\"\nfov:pause_and_toast\n",
        &[],
    ),
    (
        "musicToast:250\nmusicToast:261\nmusicFrequency:1.0\nmusicFrequency:'pause'\n",
        &[],
    ),
    (
        "version:4671\nfov:0.01\nfov:\"CONSTANT\"\nmusicToast:33\nmusicToast:\"CONSTANT\"\nmusicFrequency:1.\nfov:FREQUENT\nmusicToast:\"right\"\nmusicToast:\"never\"\nfov:\"decreased\"\nmusicToast:100\nmusicFrequency:2\n",
        &[],
    ),
    (
        "fov:\"FREQUENT\"\nmusicToast:260\nmusicToast:30\nfov:12\nmusicFrequency:CONSTANT\nmusicFrequency:12\nmusicToast:pause\nfov:30\nmusicFrequency:{}\nmusicToast:CONSTANT\n",
        &[],
    ),
    (
        "musicFrequency:\"system\"\nmusicToast:CONSTANT\nfov:FREQUENT\nmusicFrequency:100\nmusicToast:\"constant\"\nmusicToast:\"never\"\nmusicFrequency:\"Never\"\nmusicFrequency:DEFAULT\nmusicToast:CONSTANT\nmusicToast:\"CONSTANT\"\n",
        &[("musicFrequency", "DEFAULT")],
    ),
    (
        "version:4671\nfov:\"constant\"\nmusicFrequency:\"pause_and_toast\"\nmusicToast:0.1\nmusicFrequency:-1\nmusicToast:3\nmusicToast:\"crosshair\"\nmusicFrequency:\"pause\" \nfov:\"pause\" \nmusicToast:33\n",
        &[],
    ),
    (
        "musicToast:\"PAUSE\"\nmusicFrequency:\"pause\" \nmusicToast:pause\nmusicToast:'pause'\nmusicFrequency:0.9\nfov:\"pause_and_toast\"\nmusicToast:\"Never\"\nmusicToast:DEFAULT\nmusicToast:-0\nmusicFrequency:10.5\nmusicToast:\"Never\"\nfov:1.0\n",
        &[],
    ),
    (
        "version:4671\nfov:5\nmusicFrequency:[\"pause\"]\nmusicToast:CONSTANT\nmusicToast:1;2\n",
        &[("!abort", "musicToast")],
    ),
    (
        "fov:6\n",
        &[],
    ),
    (
        "musicToast:\" CONSTANT\"\n",
        &[],
    ),
    (
        "version:3900\nfov:100\nmusicToast:3\nmusicToast:261\nmusicFrequency:\u{a0}5\nmusicFrequency:10.0\nmusicFrequency:120\nmusicToast:[\"pause\"]\nmusicFrequency:261\n",
        &[],
    ),
    (
        "version:4671\nfov:-1\nfov:\"CONSTANT\"\nmusicToast:\"pause\"\nmusicFrequency:-0\nmusicToast:250\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:\"frequent\"\nmusicToast:\" CONSTANT\"\n",
        &[],
    ),
    (
        "version:3900\nfov:261\nmusicFrequency:-0\nmusicFrequency:10\nmusicFrequency:\"Never\"\nmusicFrequency:all\n",
        &[],
    ),
    (
        "version:4000\nmusicFrequency:11\nfov:\"Never\"\nmusicFrequency:\" CONSTANT\"\nfov:7\nmusicToast:12\nmusicFrequency:3\nmusicToast:.5\n",
        &[],
    ),
    (
        "musicToast:decreased\nfov:\"constant\"\n",
        &[],
    ),
    (
        "fov:32\nfov:'pause'\nmusicFrequency:\"0.5\"\n",
        &[],
    ),
    (
        "version:2555\nmusicFrequency:1\nmusicToast:never\nmusicFrequency:2\nmusicFrequency:FREQUENT\nmusicToast:TRUE\nfov:true false\nmusicFrequency:3\nmusicToast:.5\nmusicToast:true\nmusicFrequency:1.0\nmusicToast:\"Never\"\n",
        &[("!abort", "fov")],
    ),
    (
        "musicFrequency:'pause'\nmusicToast:1.0\nfov:\"constant\"\nmusicFrequency:1.0\nmusicToast:8\nmusicToast:\" CONSTANT\"\nfov:graphics\nmusicToast:2\nmusicToast:1\nmusicToast:]\nmusicFrequency:7\n",
        &[("!abort", "musicToast")],
    ),
    (
        "fov:all\nfov:33\nmusicFrequency:hotbar\n",
        &[],
    ),
    (
        "musicFrequency:pause\nmusicFrequency:FREQUENT\nmusicFrequency:1\nmusicFrequency:3\nmusicToast:CONSTANT\nfov:\"default\"\nmusicToast:-1\nmusicToast:pause\n",
        &[("musicToast", "pause")],
    ),
    (
        "musicFrequency:5\nmusicFrequency:110\nfov:\"DEFAULT\"\nmusicToast:\"pause_and_toast\"\nfov:8\nfov:0.0\nmusicFrequency:\" CONSTANT\"\nmusicToast:DEFAULT\n",
        &[],
    ),
    (
        "fov:0.30000000000000004\nmusicFrequency:\"never\nfov:CONSTANT\nmusicFrequency:5/x\nmusicFrequency:-1\nmusicToast:0.0\n",
        &[],
    ),
    (
        "version:4651\nmusicToast:\"pause\" \nmusicToast:\"DEFAULT\"\nfov:\t1\nmusicFrequency:\"DEFAULT\"\nmusicToast: \nmusicToast:all\nmusicFrequency:0.25\nmusicFrequency:off\nmusicFrequency:FREQUENT\n",
        &[("musicFrequency", "FREQUENT")],
    ),
    (
        "version:4651\nmusicFrequency:0.5\nmusicFrequency:pause\nmusicFrequency:260\nmusicFrequency:\"PAUSE\"\nmusicFrequency:32\nmusicFrequency:\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:all\nfov:0.25\nmusicFrequency:3\nmusicFrequency:120\nmusicFrequency:1\nfov:0.5\n",
        &[],
    ),
    (
        "musicFrequency:0.01\nmusicFrequency:\t1\nmusicFrequency:0.25\nmusicFrequency:261\nmusicToast:'FREQUENT'\nmusicToast:[\"pause\"]\nmusicToast:\"pause_and_toast\"\nfov:120\nfov:\"CONSTANT\"\nmusicToast:\"system\"\nmusicFrequency:\"left\"\nmusicToast:\u{feff}5\n",
        &[],
    ),
    (
        "version:1935\nmusicToast:0x10\n",
        &[],
    ),
    (
        "fov:CONSTANT\nmusicToast:FREQUENT\nmusicFrequency:0.1\nfov:\"Never\"\nmusicFrequency:0.75\nfov:260\nfov:'FREQUENT'\n",
        &[],
    ),
    (
        "version:4650\nmusicToast:9\nfov:120\nmusicToast:0.5\nmusicFrequency:1.0\nmusicToast:12\nmusicFrequency:33\nfov:never\nfov:9\nmusicToast:never\nfov:[\"pause\"]\nmusicFrequency:\"pause\"\nmusicToast:-0\n",
        &[],
    ),
    (
        "musicToast:[\"pause\"]\nmusicFrequency:True\nfov:70\nfov:[1]\n",
        &[],
    ),
    (
        "musicFrequency:[a]\nfov:4\nmusicFrequency:-Infinity\nmusicFrequency:\"constant\"\nmusicToast:[\"pause\"]\nmusicToast:\"never\"\nmusicFrequency:1\nmusicFrequency:[\nmusicFrequency:fast\nmusicToast:DEFAULT\nmusicFrequency:DEFAULT\nmusicToast:'pause'\n",
        &[("musicToast", "pause"), ("musicFrequency", "DEFAULT")],
    ),
    (
        "musicToast:0.75 \nmusicToast:261\nmusicToast:'FREQUENT'\nmusicFrequency: 5 \nmusicToast:-2147483649\nmusicToast:[\"pause\"]\n",
        &[],
    ),
    (
        "version:4671\nfov:never\nmusicFrequency:True\nfov:full\n",
        &[],
    ),
    (
        "version:2555\nmusicFrequency:\"PAUSE\"\nmusicFrequency:0.75\nmusicFrequency:\"frequent\"\nmusicFrequency:\"FREQUENT\"\nfov:1.0\nfov:\"frequent\"\nmusicToast:\"constant\"\nfov:DEFAULT\nfov:0.75 \n",
        &[("musicFrequency", "FREQUENT")],
    ),
    (
        "version:4671\nmusicToast:2\nmusicToast:'pause'\nmusicToast:\"hotbar\"\nfov:\"pause_and_toast\"\nfov:1.0\nmusicFrequency:true\nmusicFrequency:pause_and_toast\nfov:0\nmusicFrequency:\"pause_and_toast\"\nmusicToast:\"CONSTANT\"\nmusicToast:\"constant\"\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:12\nmusicFrequency:\"pause\"\nfov:\"pause\" \nmusicFrequency:\" CONSTANT\"\nfov:0.75//\nmusicFrequency:33\nmusicFrequency:CONSTANT\nmusicToast:-0\nmusicFrequency:-0\nmusicFrequency:0.5\nmusicFrequency:[\"pause\"]\n",
        &[("!abort", "fov")],
    ),
    (
        "version:4650\nmusicToast:10\nmusicToast:'pause'\nmusicToast:5\nmusicFrequency:\"pause\"\n",
        &[],
    ),
    (
        "version:4671\nfov:.5\nfov:pause_and_toast\nmusicFrequency:33\nmusicToast:\"pause\" \nmusicToast:9999999999\nmusicToast:9\nmusicFrequency:\"CONSTANT\"\n",
        &[("musicFrequency", "CONSTANT")],
    ),
    (
        "musicFrequency:120\nfov:\"never\"\nmusicToast:5/x\nfov:\"pause_and_toast\"\nmusicToast:DEFAULT\n",
        &[],
    ),
    (
        "version:3900\nfov:graphics\nmusicFrequency:\" CONSTANT\"\nfov:never\nfov:\"never\nmusicToast:\"PAUSE\"\nmusicFrequency:\"constant\"\nfov:never\nmusicFrequency:0.5\n",
        &[],
    ),
    (
        "musicToast:\"never\nmusicToast:'pause'\nmusicToast:0.9\nmusicToast:0.5\nmusicFrequency:\"never\n",
        &[("!abort", "musicFrequency")],
    ),
    (
        "version:4671\nfov:1e1\nmusicFrequency:\"frequent\"\nmusicToast:'pause'\nmusicFrequency:\"right\"\nmusicToast:110\nmusicToast:10\nmusicFrequency:all\nmusicFrequency:7\nmusicFrequency:2\nmusicToast:DEFAULT\nmusicToast:1;2\n",
        &[("!abort", "musicToast")],
    ),
    (
        "fov:\"pause\" \nmusicFrequency:1\nmusicFrequency:261\nmusicToast:-0\nmusicToast:\"never\nfov:1.0\n",
        &[("!abort", "musicToast")],
    ),
    (
        "version:4671\nmusicFrequency: \nmusicFrequency:5 x\n",
        &[("!abort", "musicFrequency")],
    ),
    (
        "musicToast:100\nmusicToast:.5\nmusicFrequency:7\nfov:\"frequent\"\nfov:\"constant\"\n",
        &[],
    ),
    (
        "musicToast:never\nmusicFrequency:12.7\n",
        &[("musicToast", "never")],
    ),
    (
        "musicFrequency:01\nmusicFrequency:12\nmusicFrequency:\" CONSTANT\"\nmusicToast:5\n",
        &[],
    ),
    (
        "fov:0.0\nfov:\"frequent\"\nmusicFrequency:32\nfov:0.6\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:\"never\"\nmusicToast:\"pause\" \nmusicToast:32\nmusicToast:\" CONSTANT\"\nmusicFrequency:\" CONSTANT\"\n",
        &[],
    ),
    (
        "musicFrequency:FREQUENT\nmusicFrequency:1;2\nmusicFrequency:\"DEFAULT\"\nfov:NaN\nfov:CONSTANT\nfov:\"Never\"\nmusicFrequency:12\nmusicToast: \nmusicToast:4.9E-324\n",
        &[],
    ),
    (
        "musicToast:-0\nmusicFrequency:120\nmusicToast:\"FREQUENT\"\nmusicToast:NaN\nmusicToast:crosshair\n",
        &[],
    ),
    (
        "fov:\"frequent\"\nmusicFrequency:\"pause\" \nmusicFrequency:DEFAULT\n",
        &[("musicFrequency", "DEFAULT")],
    ),
    (
        "fov:0.0\nmusicFrequency:\"PAUSE\"\nmusicFrequency:\"never\"\nmusicToast:'FREQUENT'\nfov:\"fancy\"\nmusicToast:1e1\nmusicToast:DEFAULT\n",
        &[],
    ),
    (
        "version:4000\nmusicFrequency:\"default\"\nmusicToast:01\nmusicToast:33\nmusicToast:-Infinity\nmusicFrequency:\"never\"\nmusicFrequency:10\nmusicToast:261\n",
        &[],
    ),
    (
        "version:4671\nfov:'pause'\nmusicToast:260\nmusicToast:#\nmusicFrequency:120\nfov:\"never\"\nmusicFrequency:\"default\"\nmusicToast:-0\nmusicFrequency:\u{a0}5\nmusicToast:\"Never\"\n",
        &[],
    ),
    (
        "musicFrequency:120\nfov:\"default\"\nfov:6\nmusicToast:0x10\nmusicFrequency:decreased\nmusicToast:\" CONSTANT\"\nmusicToast:12\nmusicFrequency:NaN\nmusicFrequency:5\nmusicToast:\" CONSTANT\"\n",
        &[],
    ),
    (
        "musicToast:1.0\nmusicToast:1\nmusicToast:2\nmusicFrequency:[\"pause\"]\nmusicFrequency:\"never\n",
        &[("!abort", "musicFrequency")],
    ),
    (
        "musicToast:\"Never\"\nfov:12\nmusicToast:1e400\nfov:CONSTANT\nmusicFrequency:3\nmusicToast:\"pause\"\nmusicFrequency:\"CONSTANT\"\n",
        &[("musicToast", "pause"), ("musicFrequency", "CONSTANT")],
    ),
    (
        "musicToast:\"pause\"\nfov:{}\nfov:-1\nmusicToast:1\nmusicToast:0.009\nmusicFrequency:#\nmusicFrequency:260\n",
        &[],
    ),
    (
        "version:4671\nfov:2\nmusicFrequency:-2147483649\nmusicFrequency:1.5\nfov:decreased\nmusicToast:\"default\"\nmusicFrequency:\t1\nfov:12.7\n",
        &[],
    ),
    (
        "fov:5\u{a0}\nmusicToast:\"never\"\nmusicToast:\"never\"\nmusicToast:DEFAULT\nmusicToast:never\nmusicToast:32\nfov:1.0\nmusicToast:\"pause_and_toast\"\nmusicFrequency:pause\nmusicFrequency:-0.25\nmusicToast:5\n",
        &[],
    ),
    (
        "version:4671\nfov:33\nmusicToast:\"pause\"\nmusicToast:hidden\nfov:'pause'\nmusicToast:0.1\nmusicToast:FREQUENT\nfov:10\nmusicToast:a:b\nmusicFrequency:'pause'\n",
        &[("!abort", "musicToast")],
    ),
    (
        "musicFrequency:\"pause_and_toast\"\nmusicToast:pause_and_toast\nmusicFrequency:5\nmusicToast:#\nmusicFrequency:5 x\nfov:\"PAUSE\"\nmusicFrequency:100\nmusicToast:\"right\"\nmusicFrequency:-0\nmusicToast:0.75\nfov:1.0\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:10\nmusicToast:\"pause_and_toast\"\nmusicToast:0.5\nfov:12\nmusicToast:CONSTANT\nmusicToast:-1\nmusicFrequency:\"constant\"\nmusicFrequency:\"never\"\nfov:\"frequent\"\nmusicFrequency:33\nmusicFrequency:\"pause_and_toast\"\n",
        &[],
    ),
    (
        "version:3900\nmusicFrequency:100\nmusicFrequency:1.0\n",
        &[],
    ),
    (
        "musicToast:FREQUENT\nmusicToast:\"pause_and_toast\"\nfov:\"pause_and_toast\"\nmusicFrequency:2147483648\n",
        &[("musicToast", "pause_and_toast")],
    ),
    (
        "fov:[]\nmusicToast:12\nmusicToast:1e1\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:-Infinity\nmusicFrequency:100\nmusicToast:\"fast\"\nmusicFrequency:\"pause\" \nmusicToast:[1]\nmusicToast:0.5\nmusicToast:1\nfov:-0\nmusicToast:0.5\nfov:DEFAULT\nmusicFrequency:pause_and_toast\nmusicToast:pause_and_toast\n",
        &[("musicToast", "pause_and_toast")],
    ),
    (
        "version:3900\nmusicToast:260\nmusicFrequency:\"pause_and_toast\"\nmusicToast:-1\n",
        &[],
    ),
    (
        "version:1935\nmusicToast:[\"pause\"]\nmusicToast:\"PAUSE\"\nfov:120\nmusicFrequency:{}\n",
        &[],
    ),
    (
        "version:2555\nmusicToast:0.75 \nmusicToast:\u{a0}5\nmusicFrequency:2\nmusicToast:\"never\"\nmusicFrequency:#\nmusicToast:1\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:CONSTANT\nmusicToast:hidden\nmusicToast:260\nmusicFrequency:\"Never\"\nmusicFrequency:FREQUENT\nmusicToast:0\nmusicFrequency:110\nmusicToast:[]\nmusicToast:\"never\nmusicFrequency:110\n",
        &[("!abort", "musicToast")],
    ),
    (
        "version:1935\nmusicFrequency:01\nfov:pause\nfov:32\nfov:261\nmusicToast:120\nfov:\"constant\"\nfov:pause_and_toast\nmusicToast:'FREQUENT'\n",
        &[],
    ),
    (
        "musicToast:\"Never\"\nmusicToast:\"PAUSE\"\nmusicFrequency:\"frequent\"\nmusicToast:\"fancy\"\nmusicFrequency:[\"pause\"]\nmusicFrequency:1.5\nmusicFrequency:\"never\"\nfov:\"frequent\"\nmusicToast:left\nmusicFrequency:never\nmusicFrequency:[\"pause\"]\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:32\nmusicToast:1;2\nfov:-0\nmusicFrequency:'FREQUENT'\nfov:pause\nfov:30\nmusicToast:0.5\nmusicFrequency:0.5\n",
        &[],
    ),
    (
        "musicToast:0x10\nmusicToast:100\nmusicToast:\"pause\"\nmusicFrequency:\"default\"\nmusicFrequency:'FREQUENT'\n",
        &[("musicToast", "pause"), ("musicFrequency", "FREQUENT")],
    ),
    (
        "fov:7\nmusicToast:0.25\nfov:DEFAULT\nmusicToast:\"PAUSE\"\nfov:'pause'\n",
        &[],
    ),
    (
        "musicFrequency:\"FREQUENT\"\nmusicToast:2\nmusicFrequency:DEFAULT\nmusicToast:[a]\nmusicFrequency:hotbar\nfov:0\nmusicFrequency:never\nmusicFrequency:0.75//\nmusicFrequency:32\nmusicToast:\"never\"\nmusicFrequency:pause_and_toast\n",
        &[("musicToast", "never")],
    ),
    (
        "musicToast:\"PAUSE\"\nmusicFrequency:10\nmusicToast:\"FREQUENT\"\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:120\nmusicToast:\"never\"\nfov:\"never\"\nmusicToast:\"pause\"\n",
        &[("musicToast", "pause")],
    ),
    (
        "fov:pause_and_toast\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:\"PAUSE\"\nmusicFrequency:-1e400\nmusicFrequency:12\nmusicToast:1\nmusicToast:\"constant\"\nmusicToast:\"crosshair\"\nmusicFrequency:\"FREQUENT\"\nmusicFrequency:pause_and_toast\nmusicToast:[\"pause\"]\nmusicFrequency:a:b\n",
        &[("!abort", "musicFrequency")],
    ),
    (
        "version:4650\nmusicFrequency:a:b\nmusicFrequency:1.0\n",
        &[],
    ),
    (
        "fov:12\nmusicFrequency:0.25\nmusicFrequency:\"never\nmusicFrequency:9\nmusicToast:10.0\nmusicToast:[\"pause\"]\nmusicFrequency:a:b\nmusicFrequency:right\nmusicFrequency:\"crosshair\"\nmusicToast:\"Never\"\nmusicFrequency:never\nmusicFrequency:0.9\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:0.0\nmusicFrequency:\"DEFAULT\"\nmusicFrequency:\"FREQUENT\"\nmusicFrequency:33\nfov:250\nmusicFrequency:'FREQUENT'\nmusicToast:FREQUENT\nmusicToast:never\nmusicFrequency:\"DEFAULT\"\nmusicToast:'FREQUENT'\nmusicToast:\"pause\"\n",
        &[("musicToast", "pause"), ("musicFrequency", "DEFAULT")],
    ),
    (
        "version:4000\nmusicFrequency:CONSTANT\nmusicFrequency:\"default\"\nmusicToast:\"pause\"\nfov:\"PAUSE\"\nfov:\"PAUSE\"\nmusicToast:\"never\"\nmusicToast:\"PAUSE\"\nmusicFrequency:Infinity\nmusicFrequency:DEFAULT\nmusicToast:\"never\"\n",
        &[("musicToast", "never"), ("musicFrequency", "DEFAULT")],
    ),
    (
        "musicFrequency:10.0\nmusicToast:FREQUENT\nmusicFrequency:\"PAUSE\"\nmusicToast:2\nmusicToast:3\nmusicToast:never\nmusicToast:pause\nmusicToast:0\nmusicFrequency:[\"pause\"]\nfov:0.9\nmusicFrequency:never\nmusicFrequency:CONSTANT\n",
        &[("musicFrequency", "CONSTANT")],
    ),
    (
        "musicToast:\"constant\"\nmusicFrequency:never\nmusicFrequency:\"frequent\"\nmusicFrequency:\"constant\"\nmusicToast:12\nfov:CONSTANT\nmusicToast:-0\n",
        &[],
    ),
    (
        "musicToast:'0.5'\nmusicToast:\"DEFAULT\"\n",
        &[],
    ),
    (
        "musicToast:\"never\nmusicFrequency:\"pause\"\nmusicFrequency:pause\n",
        &[("!abort", "musicToast")],
    ),
    (
        "version:4671\nmusicToast:-0\nmusicFrequency:\"pause\"\nfov:100\nmusicToast:2\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:-0\nmusicFrequency:0.9\nmusicFrequency:7\nmusicToast:\" CONSTANT\"\nmusicFrequency:5\nmusicToast:0.9\nfov:\"Never\"\nmusicToast:10\nmusicToast:\"crosshair\"\n",
        &[],
    ),
    (
        "musicFrequency:\"FREQUENT\"\nmusicFrequency:0.75//\nfov:\" CONSTANT\"\nmusicFrequency:#\n",
        &[],
    ),
    (
        "version:4671\nfov:7\nmusicToast:\"never\nmusicToast:\"CONSTANT\"\nmusicToast:graphics\nfov:2\nmusicFrequency:pause\nmusicToast:[\"pause\"]\n",
        &[],
    ),
    (
        "version:4651\nmusicFrequency:crosshair\nmusicFrequency:1.25\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:TRUE\nmusicFrequency:2147483648\nmusicFrequency:\"left\"\nmusicToast:0.4375\nmusicFrequency:\"pause\" \nmusicFrequency:\"fancy\"\nfov:pause_and_toast\nmusicFrequency:\"fast\"\nmusicFrequency:CONSTANT\nfov:0.0\nmusicFrequency:12\nmusicToast:7\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:\"pause\" \nmusicToast:7\nmusicToast:33\nfov:3\nmusicFrequency:\"frequent\"\nmusicFrequency:\"never\nmusicFrequency:33\nmusicToast:1.25\n",
        &[],
    ),
    (
        "version:4671\nfov:CONSTANT\nmusicFrequency:FREQUENT\nfov:1.0\nmusicToast:never\nmusicFrequency:-0\nfov:1e400\nmusicToast:10.5\nmusicToast:1.5\nfov:DEFAULT\nmusicToast:[\"pause\"]\n",
        &[],
    ),
    (
        "version:4651\nmusicFrequency:0.5\nmusicFrequency:2.0\nmusicFrequency:100\nfov:CONSTANT\nmusicFrequency:\nmusicFrequency:7\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:DEFAULT\nmusicToast:\"pause_and_toast\"\nmusicFrequency:10\nfov:\"PAUSE\"\nfov:DEFAULT\nmusicToast:\"constant\"\nfov:pause\nmusicFrequency:\"FREQUENT\"\nmusicFrequency:'pause'\nmusicToast:2\n",
        &[],
    ),
    (
        "version:3900\nmusicToast:/*c*/0.75\nfov:-1e400\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:7\nmusicToast:\"left\"\nmusicFrequency:never\nfov:DEFAULT\n",
        &[],
    ),
    (
        "version:4671\nfov:-Infinity\nmusicToast:5\nfov:'pause'\nfov:\"FREQUENT\"\nmusicFrequency:pause\nmusicToast:DEFAULT\nfov:\"PAUSE\"\nmusicFrequency:\"pause\" \nfov:\"CONSTANT\"\nfov:\"decreased\"\nmusicFrequency:\"default\"\n",
        &[],
    ),
    (
        "version:4650\nmusicFrequency:\"DEFAULT\"\nmusicFrequency:\"FREQUENT\"\n",
        &[("musicFrequency", "FREQUENT")],
    ),
    (
        "version:4671\nfov:6\nmusicToast:120\nmusicToast:\"true\"\nmusicFrequency:[\"pause\"]\nmusicToast:\"default\"\nmusicToast:2\nmusicToast:0\nfov:FREQUENT\nmusicFrequency:\"pause\"\nmusicFrequency:\"never\"\nmusicFrequency:FREQUENT\nmusicToast:\"constant\"\n",
        &[("musicFrequency", "FREQUENT")],
    ),
    (
        "musicToast:0\nmusicToast:0.5\nfov:\"PAUSE\"\nmusicToast:pause_and_toast\nfov:0.75\nmusicFrequency:FREQUENT\nmusicToast:\"frequent\"\nmusicFrequency:0.5\nfov:\"never\nmusicFrequency:33\n",
        &[("!abort", "fov")],
    ),
    (
        "version:4671\nmusicToast:'pause'\nmusicToast:1\nfov:]\nmusicFrequency:\" CONSTANT\"\nmusicToast:pause\nmusicFrequency:'FREQUENT'\nmusicToast:\"frequent\"\nmusicToast:\"pause_and_toast\"\nfov:\"pause_and_toast\"\n",
        &[("musicToast", "pause_and_toast"), ("musicFrequency", "FREQUENT")],
    ),
    (
        "musicToast:5\nmusicToast:120\nmusicToast:\"pause_and_toast\"\nfov:hidden\nmusicFrequency:right\nmusicToast:DEFAULT\nfov:-1e400\nfov:33\nmusicToast:0\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:never\nfov:0.5\nmusicFrequency:FREQUENT\nmusicFrequency:0\nmusicFrequency:\"FREQUENT\"\n",
        &[("musicFrequency", "FREQUENT")],
    ),
    (
        "musicToast:FREQUENT\nmusicFrequency:120\nmusicFrequency:7\nmusicFrequency:\"default\"\nmusicFrequency:[\"pause\"]\nfov:9999999999\nmusicToast:\"PAUSE\"\nmusicToast:\"PAUSE\"\nmusicFrequency:\"frequent\"\nmusicFrequency:[\"pause\"]\n",
        &[],
    ),
    (
        "musicFrequency:true false\nmusicToast:260\nmusicFrequency:3\nmusicToast:'pause'\nmusicFrequency:FREQUENT\nfov:10.5\nmusicToast:\"CONSTANT\"\nfov:'FREQUENT'\nfov:-0\nmusicToast:\"default\"\nfov:\"decreased\"\n",
        &[("musicFrequency", "FREQUENT")],
    ),
    (
        "version:4671\nfov:\"constant\"\nmusicToast:FREQUENT\nmusicFrequency:120\n",
        &[],
    ),
    (
        "musicFrequency:\"DEFAULT\"\nmusicFrequency:pause_and_toast\nmusicToast:CONSTANT\nmusicToast:\"CONSTANT\"\nmusicToast:0\nmusicFrequency:1.5\nfov:\"DEFAULT\"\nmusicFrequency:DEFAULT\n",
        &[("musicFrequency", "DEFAULT")],
    ),
    (
        "version:4000\nfov:\"pause_and_toast\"\nmusicToast:0\nmusicToast:1e1\nmusicFrequency:never\nmusicFrequency:DEFAULT\nfov:10.0\nfov:\"hotbar\"\nmusicFrequency:-1\nmusicFrequency:\"pause\"\nfov:5\nmusicToast:\"left\"\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:DEFAULT\nmusicFrequency:\" CONSTANT\"\nmusicToast:\"PAUSE\"\nmusicFrequency:CONSTANT\nmusicFrequency:-0\nmusicToast:\"PAUSE\"\nmusicFrequency:\"frequent\"\nmusicToast:\"CONSTANT\"\nmusicFrequency:0.25\nfov:pause_and_toast\nmusicFrequency:5\nmusicFrequency:\"never\"\n",
        &[],
    ),
    (
        "musicToast:2\nmusicToast:\" CONSTANT\"\nmusicFrequency:FREQUENT\nmusicFrequency:CONSTANT\nmusicFrequency:\"default\"\nmusicFrequency:-0\nfov:260\nmusicToast:\"never\"\nfov:pause\nmusicFrequency:'pause'\nfov:2\nmusicFrequency:'pause'\n",
        &[("musicToast", "never")],
    ),
    (
        "musicFrequency:0\nmusicToast:16\nfov:0.0\nmusicFrequency:NaN\n",
        &[],
    ),
    (
        "fov:1\nfov:0.0\nmusicToast:\"FREQUENT\"\nmusicFrequency:hotbar\nmusicFrequency:\"constant\"\n",
        &[],
    ),
    (
        "version:4671\nfov:0.25\nmusicToast:0.0\nmusicFrequency:-1\nfov:100\nmusicToast:\"pause\"\n",
        &[("musicToast", "pause")],
    ),
    (
        "version:4650\nmusicToast:\"never\nmusicFrequency:\"PAUSE\"\nmusicToast:True\nmusicFrequency:1E-2\nmusicToast:-Infinity\nmusicToast:-1e400\n",
        &[],
    ),
    (
        "musicFrequency:-0\n",
        &[],
    ),
    (
        "fov:pause\nfov:\"system\"\nmusicToast:\"left\nfov:\"CONSTANT\"\nmusicFrequency:\"pause_and_toast\"\nmusicToast:never\nmusicFrequency:\"decreased\"\nmusicToast:-0\nmusicToast:100\nmusicFrequency:\"pause_and_toast\"\nmusicToast:11\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:\"PAUSE\"\nfov:TRUE\nmusicToast:\u{feff}5\nmusicFrequency:\"never\"\nmusicFrequency:0\nmusicFrequency:\"constant\"\nmusicToast:[\"pause\"]\nmusicToast:110\nmusicToast:\"pause\" \nfov:\"pause\"\nmusicToast:\" CONSTANT\"\nmusicFrequency:\"default\"\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:2147483648\n",
        &[],
    ),
    (
        "version:4671\nfov:DEFAULT\nmusicToast:\"frequent\"\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:\"Never\"\nmusicToast:-1\nmusicToast:1\nfov:3\nmusicToast:1\nfov:[\"pause\"]\nmusicFrequency:'pause'\nmusicFrequency:\"default\"\nfov:\"default\"\nfov:260\nmusicFrequency:\"never\nmusicToast:5\n",
        &[("!abort", "musicFrequency")],
    ),
    (
        "musicFrequency:5\nmusicToast:-Infinity\n",
        &[],
    ),
    (
        "musicToast:5\u{a0}\nmusicFrequency:\"crosshair\"\n",
        &[],
    ),
    (
        "musicToast:\"Never\"\nmusicFrequency:\"system\"\nmusicToast:32\nmusicToast:-0\nmusicToast:\"Never\"\nmusicToast:\"DEFAULT\"\n",
        &[],
    ),
    (
        "musicFrequency:\"pause_and_toast\"\nmusicToast:never\nfov:\"default\"\nmusicToast:\"true\"\nmusicFrequency:1\nmusicFrequency:\"default\"\nmusicFrequency:260\nfov:[\"pause\"]\nmusicToast:1E-2\nmusicToast:0.4375\n",
        &[],
    ),
    (
        "musicFrequency:True\nmusicToast:crosshair\nfov:0.9\nmusicFrequency:pause\nfov:-0\nmusicToast:pause\nmusicToast:\" CONSTANT\"\nmusicFrequency:0\nmusicFrequency:0\nfov:250\n",
        &[],
    ),
    (
        "musicToast:full\nmusicFrequency:\"PAUSE\"\n",
        &[],
    ),
    (
        "musicFrequency:pause_and_toast\nmusicToast:-0\nmusicFrequency:FREQUENT\n",
        &[("musicFrequency", "FREQUENT")],
    ),
    (
        "version:4671\nfov:pause_and_toast\nmusicToast:\"default\"\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:\u{feff}5\nmusicFrequency:2\nmusicFrequency:fancy\nfov:\"constant\"\nfov:CONSTANT\nmusicToast:11\nmusicFrequency:\"Never\"\nmusicToast:5\nmusicFrequency:12\nmusicToast:110\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:2\nmusicFrequency:DEFAULT\nmusicToast:\"CONSTANT\"\nmusicToast:0.1\nmusicFrequency:\" CONSTANT\"\nmusicFrequency:\"constant\"\n",
        &[],
    ),
    (
        "musicFrequency:[\"pause\"]\nmusicToast:\"never\n",
        &[("!abort", "musicToast")],
    ),
    (
        "musicFrequency:01\nmusicToast:DEFAULT\nmusicToast:120\nfov:\"hotbar\"\nfov:0.75//\n",
        &[("!abort", "fov")],
    ),
    (
        "musicToast:'0.5'\n",
        &[],
    ),
    (
        "musicFrequency:FREQUENT\nmusicToast:\"pause\"\nfov:0.30000000000000004\n",
        &[("musicToast", "pause"), ("musicFrequency", "FREQUENT")],
    ),
    (
        "musicToast:DEFAULT\nfov:7\nfov:never\nmusicFrequency:\"pause_and_toast\"\nmusicFrequency:FREQUENT\nmusicToast:'FREQUENT'\nfov:minimal\nfov:full\nmusicFrequency:\"pause\"\nmusicFrequency:\nmusicFrequency:pause_and_toast\n",
        &[],
    ),
    (
        "musicFrequency:'FREQUENT'\nmusicToast:260\nmusicFrequency:fast\nmusicToast:01\nfov:\"constant\"\nmusicToast:FREQUENT\nmusicFrequency:never\nmusicToast:\"pause\" \nmusicFrequency:DEFAULT\n",
        &[("musicToast", "pause"), ("musicFrequency", "DEFAULT")],
    ),
    (
        "musicFrequency:\"frequent\"\nfov:fancy\nmusicFrequency:0.1\nmusicFrequency:pause\nmusicToast:#\nmusicToast:\"pause_and_toast\"\n",
        &[("musicToast", "pause_and_toast")],
    ),
    (
        "version:4671\nmusicFrequency:\"PAUSE\"\nmusicToast:\"Never\"\nmusicToast:2\nmusicFrequency:false\nmusicToast:[\"a\",\"b\"]\nmusicFrequency:\"PAUSE\"\nmusicToast:\"constant\"\nmusicToast:pause\nmusicToast:True\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:\"never\"\nmusicToast:'FREQUENT'\nmusicFrequency:0.5\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:null\nmusicToast:\"DEFAULT\"\nmusicFrequency:\"constant\"\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:pause_and_toast\nmusicToast:12\nmusicToast:DEFAULT\n",
        &[],
    ),
    (
        "musicFrequency:[\"pause\"]\nfov:'pause'\nmusicFrequency:\" CONSTANT\"\nmusicToast:5/x\nmusicFrequency:2\n",
        &[("!abort", "musicToast")],
    ),
    (
        "version:2555\nmusicFrequency:120\nfov:fancy\nmusicToast:\"never\nmusicFrequency:\" CONSTANT\"\n",
        &[("!abort", "musicToast")],
    ),
    (
        "version:4000\nmusicFrequency:\"frequent\"\nfov:\"pause\" \nmusicFrequency:system\nmusicToast:\"never\"\nfov:5\nmusicToast:pause\n",
        &[("musicToast", "pause")],
    ),
    (
        "musicToast:7\nmusicFrequency:110\nmusicToast:\"Never\"\nmusicToast:-1\nmusicToast:\"frequent\"\nmusicFrequency:10\n",
        &[],
    ),
    (
        "musicFrequency:\"pause\" \nmusicFrequency:'FREQUENT'\nmusicFrequency:\"frequent\"\nmusicFrequency:\"pause\" \nmusicToast:pause\n",
        &[("musicToast", "pause")],
    ),
    (
        "musicFrequency:\nmusicFrequency:32\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:3\nmusicToast:\"hotbar\"\nmusicToast:0.0\nmusicToast:0\nmusicToast:100\nmusicToast:\"decreased\"\nmusicFrequency:5\u{a0}\nmusicFrequency:2\nmusicToast:\"frequent\"\nmusicToast:0.5\n",
        &[],
    ),
    (
        "version:1935\nmusicToast:\"DEFAULT\"\nfov:\"PAUSE\"\nmusicToast:\"DEFAULT\"\nmusicFrequency:never\nmusicFrequency:[\"pause\"]\nmusicToast:pause_and_toast\nmusicFrequency:-0\nmusicToast:\"hotbar\"\nmusicToast:16\nmusicFrequency:8\nmusicFrequency:261\nmusicToast:100\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:true\nfov:FREQUENT\nmusicFrequency:0.5\nfov:\"FREQUENT\"\nmusicToast:\"never\nmusicToast:'FREQUENT'\nmusicToast:pause\nmusicToast:\"frequent\"\nmusicToast:\"default\"\n",
        &[],
    ),
    (
        "version:3900\nfov:never\nfov:graphics\nfov:null\nmusicToast:\"left\nmusicFrequency:FREQUENT\nmusicFrequency:DEFAULT\nmusicFrequency:'pause'\nmusicFrequency:\" CONSTANT\"\nmusicToast:\"pause_and_toast\"\nmusicToast:0.6\nmusicToast:\" CONSTANT\"\nmusicFrequency:6\n",
        &[],
    ),
    (
        "fov:-2147483649\nfov:\"constant\"\nfov:FREQUENT\nmusicToast:\"constant\"\nmusicToast:off\nmusicFrequency:\"FREQUENT\"\nmusicToast:3\nmusicFrequency:0.5\nmusicToast:\"hotbar\"\nfov:]\nfov:\"hotbar\"\n",
        &[],
    ),
    (
        "version:1935\nmusicFrequency:\"constant\"\nmusicToast:32\nfov:-1\n",
        &[],
    ),
    (
        "version:2555\nmusicToast:32\nfov:\"never\nmusicFrequency:12\nmusicFrequency:\"right\"\nmusicFrequency:'FREQUENT'\nmusicToast:0.0\nmusicToast:\"default\"\nfov:2\n",
        &[("musicFrequency", "FREQUENT")],
    ),
    (
        "version:4650\nmusicToast:0x10\nmusicFrequency:-1\nmusicFrequency:\"CONSTANT\"\nmusicFrequency:\"Never\"\nfov:\"left\"\nmusicFrequency:hidden\nmusicToast:\" CONSTANT\"\nmusicFrequency:0.6\nmusicFrequency:6\nmusicToast:1\nmusicFrequency:7\nfov:4\n",
        &[],
    ),
    (
        "musicFrequency:0.0\nmusicFrequency:16\n",
        &[],
    ),
    (
        "musicToast:full\nmusicToast:DEFAULT\nmusicFrequency:-0\n",
        &[],
    ),
    (
        "musicToast:\"fast\"\nfov:\"never\"\nmusicToast:\"pause\"\nmusicFrequency:[1]\nmusicToast:never\nmusicFrequency:5\nmusicToast:\"decreased\"\nfov:\"FREQUENT\"\nfov:0\nmusicToast:\"PAUSE\"\nmusicFrequency:120\nfov:0.009\n",
        &[],
    ),
    (
        "musicToast:\"constant\"\nmusicFrequency:system\nmusicToast:8\nmusicToast:-1\nmusicFrequency:CONSTANT\nfov:'pause'\nmusicToast:0\nmusicFrequency:260\nmusicFrequency:70\n",
        &[],
    ),
    (
        "fov:0\nmusicToast:1.0\nmusicFrequency:\"DEFAULT\"\nmusicFrequency:0.0\nmusicToast:FREQUENT\nmusicToast:\"never\nmusicToast:0.0\n",
        &[],
    ),
    (
        "musicToast:pause\nmusicFrequency:\"pause\"\nmusicToast:0.0\nmusicToast:\"pause_and_toast\"\nfov:2\n",
        &[("musicToast", "pause_and_toast")],
    ),
    (
        "version:4671\nmusicFrequency:all\nmusicToast:-0\nfov:[\"pause\"]\nmusicFrequency:\" CONSTANT\"\nmusicFrequency:260\n",
        &[],
    ),
    (
        "musicFrequency:6\nmusicToast:8\nmusicFrequency:pause\nmusicFrequency:off\nmusicFrequency:#\nfov:0.30000000000000004\nmusicToast:'pause'\n",
        &[("musicToast", "pause")],
    ),
    (
        "version:4671\nmusicToast:0.5\nmusicToast:\"pause_and_toast\"\nmusicToast:'FREQUENT'\nmusicToast:\"PAUSE\"\n",
        &[],
    ),
    (
        "version:4671\nfov:12\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:pause_and_toast\nfov:\" CONSTANT\"\nmusicToast:\"constant\"\nmusicToast:\"frequent\"\nmusicFrequency:pause_and_toast\nmusicFrequency:\"default\"\nmusicToast:pause_and_toast\nfov:DEFAULT\nfov:-0\nfov:9\n",
        &[("musicToast", "pause_and_toast")],
    ),
    (
        "version:1935\nmusicFrequency:\"PAUSE\"\nmusicToast:32\nmusicToast:12\nfov:left\nmusicToast:never\nmusicToast:\"pause\" \nmusicToast:FREQUENT\nmusicFrequency:\"frequent\"\nmusicToast:.5\nfov:crosshair\nfov:260\nmusicToast:\"CONSTANT\"\n",
        &[],
    ),
    (
        "version:4671\nfov:\"constant\"\nfov:0.75 \nmusicToast:11\nmusicFrequency:9\n",
        &[],
    ),
    (
        "version:4671\nfov:NaN\nmusicToast:0.9\nmusicToast:\"constant\"\nmusicFrequency:\"never\nfov:120\nmusicFrequency:'pause'\n",
        &[],
    ),
    (
        "version:4650\nmusicFrequency:10.0\nmusicToast:\"Never\"\n",
        &[],
    ),
    (
        "version:4650\nmusicFrequency:FREQUENT\nmusicFrequency:'pause'\n",
        &[],
    ),
    (
        "musicToast:3\nmusicToast: 5 \nmusicToast:\"FREQUENT\"\nmusicFrequency:[]\nmusicToast:3\nmusicToast:-0\nmusicToast:\" CONSTANT\"\nmusicToast:\"CONSTANT\"\nmusicToast:7\nmusicFrequency:\"PAUSE\"\nmusicToast:\"FREQUENT\"\nfov:\"frequent\"\n",
        &[],
    ),
    (
        "fov:2\nmusicFrequency:\"never\nmusicToast:0\nmusicFrequency:[]\nmusicToast:hidden\nmusicFrequency:\"pause\" \nmusicToast:0.1\nfov:\"never\"\nfov:\"pause\" \nmusicFrequency:[]\nmusicFrequency:3\n",
        &[],
    ),
    (
        "version:2555\nmusicToast:\"pause\"\nmusicFrequency:\"PAUSE\"\nmusicToast:[\"pause\"]\nmusicToast:\"DEFAULT\"\nmusicFrequency:\"frequent\"\nmusicFrequency:10.5\nmusicFrequency:[a]\nmusicToast:\"FREQUENT\"\nmusicFrequency:0\n",
        &[],
    ),
    (
        "version:4651\nmusicToast:0.0\nmusicToast:33\nmusicToast:5\nmusicFrequency:33\nmusicToast:NaN\n",
        &[],
    ),
    (
        "musicFrequency:pause\nmusicToast:5\u{a0}\nmusicToast:DEFAULT\nmusicToast:\"CONSTANT\"\nmusicFrequency:6\nmusicFrequency:'0.5'\n",
        &[],
    ),
    (
        "musicFrequency:CONSTANT\nmusicFrequency:100\nmusicFrequency:\"frequent\"\nmusicToast:never\n",
        &[("musicToast", "never")],
    ),
    (
        "version:4651\nmusicToast:\"DEFAULT\"\nmusicFrequency:5 x\nmusicFrequency:CONSTANT\nmusicFrequency:/*c*/0.75\nmusicToast:0.25\nmusicToast:261\nfov:DEFAULT\nfov:CONSTANT\nmusicFrequency:1e400\nmusicFrequency:[\"pause\"]\nmusicToast:FREQUENT\n",
        &[],
    ),
    (
        "musicToast:\"decreased\"\nfov:5\nfov:260\nmusicFrequency:\" CONSTANT\"\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:never\nmusicFrequency:32\nmusicFrequency:5 x\nmusicToast:12\nmusicToast:\"constant\"\nmusicFrequency:\"PAUSE\"\nmusicToast:0\nmusicToast:\"frequent\"\n",
        &[],
    ),
    (
        "musicFrequency:10\nmusicFrequency:[\"a\",\"b\"]\nmusicToast:DEFAULT\nmusicFrequency:\"Never\"\n",
        &[],
    ),
    (
        "version:3900\nmusicToast:CONSTANT\nmusicFrequency:\"DEFAULT\"\nmusicFrequency:0.5\nfov:\"pause_and_toast\"\nfov:pause\n",
        &[],
    ),
    (
        "musicFrequency:TRUE\nmusicToast:\"constant\"\nmusicFrequency:\"CONSTANT\"\nmusicFrequency:\"Never\"\nmusicFrequency:\"pause\"\nfov:\" CONSTANT\"\nfov:32\nmusicToast:[]\nmusicToast:NaN\n",
        &[],
    ),
    (
        "fov:\"pause\"\nmusicToast:33\nfov:\"pause\"\nmusicToast:\"constant\"\nmusicToast:0.01\nmusicFrequency:pause_and_toast\nmusicFrequency:'pause'\nmusicFrequency:100\nmusicFrequency:0.5\nmusicFrequency:3\nmusicToast:5\nmusicToast:\"system\"\n",
        &[],
    ),
    (
        "musicToast:\"decreased\"\nmusicToast:[\"a\",\"b\"]\nfov:CONSTANT\nmusicToast:\"crosshair\"\nmusicFrequency:CONSTANT\nfov:'pause'\n",
        &[("musicFrequency", "CONSTANT")],
    ),
    (
        "musicFrequency:\"FREQUENT\"\nmusicFrequency:\"never\"\nfov:260\nfov:\"FREQUENT\"\nmusicFrequency:\" CONSTANT\"\nmusicToast:graphics\nmusicToast:\"left\"\nmusicFrequency:5\nmusicFrequency:\"PAUSE\"\nmusicFrequency:never\n",
        &[],
    ),
    (
        "musicToast:-1e400\nmusicFrequency:\"frequent\"\nmusicToast:\"FREQUENT\"\n",
        &[],
    ),
    (
        "version:4651\nmusicFrequency:3\nfov:never\nmusicFrequency:-0\nfov:32\nmusicToast:\"Never\"\nmusicFrequency:0.75\nfov:5/x\nmusicToast:all\nmusicToast:\"pause\"\nfov:pause_and_toast\n",
        &[("musicToast", "pause")],
    ),
    (
        "version:4671\nfov:120\nmusicFrequency:\"pause_and_toast\"\nfov:\"default\"\nmusicToast:\"Never\"\nmusicToast:\n",
        &[],
    ),
    (
        "version:3900\nmusicFrequency:0\nmusicToast:DEFAULT\nmusicFrequency:9999999999\nmusicToast:260\nmusicFrequency:DEFAULT\nmusicToast:'FREQUENT'\nmusicToast:-0.25\n",
        &[("musicFrequency", "DEFAULT")],
    ),
    (
        "fov:0.30000000000000004\nmusicFrequency:#\nmusicToast:never\nfov:0.25\nmusicFrequency:0.75 \nmusicToast:0\nfov:\" CONSTANT\"\nmusicToast:pause_and_toast\nmusicToast:10\n",
        &[],
    ),
    (
        "musicFrequency:DEFAULT\nmusicFrequency:\"default\"\nmusicFrequency:\"never\"\nfov:12\nmusicFrequency:'pause'\nmusicFrequency:0.25\nmusicToast:\"DEFAULT\"\nmusicToast:\nmusicFrequency:\"pause\" \nfov:5\u{a0}\n",
        &[],
    ),
    (
        "musicToast:2\nmusicToast:\"system\"\nmusicToast:\"default\"\nmusicToast:\"never\"\nmusicFrequency:0.5\nfov:7\nmusicToast:2\nmusicToast:Infinity\nmusicFrequency:\" CONSTANT\"\nmusicToast:\"pause\" \nmusicToast:0\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:12\nmusicFrequency:\"\"\nmusicFrequency:32\nmusicToast:'pause'\nmusicFrequency:\"Never\"\nmusicToast:\"pause\"\nfov:[1]\nmusicToast: 5 \nmusicToast:\"pause\" \nmusicToast:\"constant\"\nmusicFrequency:'FREQUENT'\n",
        &[("musicFrequency", "FREQUENT")],
    ),
    (
        "version:4671\nmusicFrequency:\"decreased\"\nmusicToast:100\nfov:NaN\nmusicToast:\"pause_and_toast\"\nmusicToast:'FREQUENT'\nmusicFrequency:\"constant\"\n",
        &[],
    ),
    (
        "fov:\" CONSTANT\"\nmusicFrequency:\"DEFAULT\"\nmusicToast:120\nmusicToast:{}\nfov:\"Never\"\nmusicToast:full\nmusicFrequency:True\nfov:-1\nmusicToast:[\"pause\"]\n",
        &[],
    ),
    (
        "version:4650\nfov:-2147483649\nmusicToast:\"pause_and_toast\"\nmusicToast:\"pause\"\nfov:32\n",
        &[("musicToast", "pause")],
    ),
    (
        "version:4671\nmusicToast:\"Never\"\nmusicFrequency:[]\n",
        &[],
    ),
    (
        "fov:1E-2\nmusicFrequency:\"never\"\nmusicFrequency:\"PAUSE\"\n",
        &[],
    ),
    (
        "fov:3\nmusicFrequency:\"PAUSE\"\nmusicFrequency:\"constant\"\nmusicToast:DEFAULT\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:\"DEFAULT\"\nmusicFrequency:120\nmusicToast:hotbar\nmusicToast:10\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:260\nmusicFrequency:\"FREQUENT\"\nmusicToast:\"frequent\"\n",
        &[("musicFrequency", "FREQUENT")],
    ),
    (
        "fov:CONSTANT\nmusicToast:100\n",
        &[],
    ),
    (
        "musicFrequency:pause_and_toast\n",
        &[],
    ),
    (
        "musicFrequency:\"constant\"\nfov:5\nmusicFrequency:pause_and_toast\nmusicFrequency:minimal\nmusicToast:pause_and_toast\nfov:4\nmusicToast:Infinity\nmusicFrequency:\"PAUSE\"\nmusicFrequency:7\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:\"Never\"\nfov:\"pause\"\nmusicFrequency:01\n",
        &[],
    ),
    (
        "version:4000\nfov:DEFAULT\nmusicToast:0.4375\nmusicFrequency:01\nmusicToast:\"pause_and_toast\"\nmusicFrequency:\"true\"\nfov:pause_and_toast\nfov:DEFAULT\nmusicFrequency:0.75\nfov:never\nmusicToast:\"constant\"\nmusicToast:0.5\nmusicFrequency:8\n",
        &[],
    ),
    (
        "musicToast:CONSTANT\nmusicFrequency:.5\nmusicToast:261\nmusicFrequency:\"pause\"\nmusicFrequency:3\nfov:4.9E-324\n",
        &[],
    ),
    (
        "version:1935\nmusicToast:\"Never\"\nfov:'pause'\nmusicFrequency:graphics\n",
        &[],
    ),
    (
        "version:4671\nfov:[\"pause\"]\nfov:'pause'\nmusicToast:0.75\nmusicFrequency:CONSTANT\nmusicFrequency:\"crosshair\"\nmusicToast:\"never\nmusicFrequency:0.6\nmusicFrequency:5 x\nmusicToast: 5 \n",
        &[("!abort", "musicFrequency")],
    ),
    (
        "version:4671\nmusicFrequency:'pause'\nmusicToast:CONSTANT\nmusicToast:\"DEFAULT\"\nfov:0.75 \nmusicFrequency:\"pause\" \nmusicFrequency:NaN\nmusicFrequency:'pause'\nmusicToast:32\nmusicFrequency:5\nfov:\" CONSTANT\"\nmusicFrequency:\"crosshair\"\nmusicFrequency:\"never\n",
        &[("!abort", "musicFrequency")],
    ),
    (
        "version:4671\nfov:[\"a\",\"b\"]\nmusicFrequency:full\nfov:\"pause\"\nmusicFrequency:7\nfov:DEFAULT\nmusicToast:\"never\n",
        &[("!abort", "musicToast")],
    ),
    (
        "musicToast:'FREQUENT'\nmusicToast:minimal\nmusicToast:FREQUENT\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:-1\nmusicToast:pause\nmusicToast:never\nmusicToast:'0.5'\nfov:'FREQUENT'\nfov:\"never\"\nmusicFrequency:1.5\nmusicToast:-1\n",
        &[],
    ),
    (
        "musicFrequency:\"CONSTANT\"\nmusicToast:never\nmusicToast:12\nmusicFrequency: 5 \nmusicFrequency:fast\nmusicFrequency:DEFAULT\n",
        &[("musicFrequency", "DEFAULT")],
    ),
    (
        "version:4000\nmusicToast:260\nmusicToast:\"DEFAULT\"\nmusicFrequency:120\nmusicFrequency:\"pause\" \nfov:'FREQUENT'\nmusicToast:never\nfov:250\nfov:'pause'\n",
        &[("musicToast", "never")],
    ),
    (
        "musicFrequency:DEFAULT\nmusicFrequency:[\"pause\"]\nmusicToast:never\nfov:120\nfov:0\nfov:\t1\nmusicFrequency:\"left\nmusicFrequency:0.75 \nmusicToast:\"never\nmusicToast:261\nmusicFrequency:-0\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:0\nmusicToast:DEFAULT\nfov:4.9E-324\nmusicToast:'FREQUENT'\n",
        &[],
    ),
    (
        "musicToast:\" CONSTANT\"\nmusicFrequency:8\nmusicFrequency:\"default\"\nmusicToast:pause\nfov:pause\nmusicFrequency:0.9\nmusicToast: \nmusicFrequency:/*c*/0.75\nfov:\"never\"\nmusicToast:261\nmusicFrequency:\"Never\"\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:1.5\nmusicFrequency:DEFAULT\n",
        &[("musicFrequency", "DEFAULT")],
    ),
    (
        "musicToast:'FREQUENT'\nmusicToast:0\nmusicToast:\"constant\"\nmusicToast:\"default\"\nmusicFrequency:'pause'\nmusicFrequency:260\nmusicToast:12\nmusicToast:]\nmusicToast:never\nmusicToast:\"PAUSE\"\nmusicFrequency:0.0\nmusicFrequency:5/x\n",
        &[("!abort", "musicFrequency")],
    ),
    (
        "musicFrequency:\"DEFAULT\"\nmusicFrequency:7\nfov:1.\nmusicToast:\"constant\"\nmusicFrequency:12.7\nmusicFrequency:\"right\"\nmusicFrequency:\"PAUSE\"\nmusicToast:'pause'\nfov:system\nmusicFrequency:0.4375\nmusicFrequency:\"constant\"\n",
        &[("musicToast", "pause")],
    ),
    (
        "version:4671\nmusicToast:\"never\"\nmusicToast:0.5\nmusicFrequency:\"never\nmusicToast:off\nmusicToast:'0.5'\nfov:\"CONSTANT\"\nfov:12\nmusicToast:5\nfov:260\n",
        &[("!abort", "musicFrequency")],
    ),
    (
        "musicFrequency:4\nmusicFrequency:'pause'\n",
        &[],
    ),
    (
        "version:3900\nmusicFrequency:16\nmusicFrequency:120\n",
        &[],
    ),
    (
        "version:4651\nmusicToast:0.75//\nmusicFrequency:pause\nmusicToast:-0\nmusicToast:\"CONSTANT\"\nfov:'FREQUENT'\nmusicToast:\"PAUSE\"\n",
        &[],
    ),
    (
        "musicFrequency:\"pause\"\nmusicToast:-0.25\nmusicFrequency:\"frequent\"\nmusicToast:\"constant\"\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:11\nmusicFrequency:FREQUENT\nmusicToast:0.0\nmusicToast:\"left\"\nfov:\"CONSTANT\"\nmusicToast:\"PAUSE\"\nmusicFrequency:\"Never\"\nfov:5\u{a0}\nmusicFrequency:33\n",
        &[],
    ),
    (
        "musicFrequency:full\nmusicToast:0.6\nmusicFrequency:\"frequent\"\nmusicFrequency:3\nmusicFrequency:\"constant\"\nmusicFrequency:graphics\nmusicToast:0.5\nfov:[\"pause\"]\nmusicFrequency:260\nmusicFrequency:\"pause\" \nmusicToast:\"pause_and_toast\"\nmusicToast:-0\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:0\nfov:33\nmusicToast:10\nmusicFrequency:7\nmusicFrequency:\" CONSTANT\"\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:\u{feff}5\nmusicFrequency:261\nmusicToast:10\nmusicFrequency:\"decreased\"\n",
        &[],
    ),
    (
        "version:2555\nmusicToast:'pause'\nfov:\"pause_and_toast\"\nmusicFrequency:FREQUENT\nmusicFrequency:10\nmusicFrequency:\"pause\" \nmusicFrequency:110\nmusicToast:0.75\nmusicToast:\"DEFAULT\"\nmusicFrequency:CONSTANT\nmusicToast:never\nfov:9999999999\nfov:\"Never\"\n",
        &[("musicToast", "never"), ("musicFrequency", "CONSTANT")],
    ),
    (
        "fov:\"constant\"\nmusicToast:\"pause\" \nmusicFrequency:DEFAULT\nmusicToast:never\nmusicFrequency:\"true\"\nmusicToast:0.30000000000000004\nmusicFrequency:0\nmusicToast:\"default\"\nfov:120\nmusicFrequency:260\nmusicToast:'pause'\n",
        &[("musicToast", "pause")],
    ),
    (
        "musicToast:11\nfov:1\nmusicFrequency:CONSTANT\nmusicToast:FREQUENT\nmusicFrequency:\"pause\"\nmusicFrequency:-0\n",
        &[],
    ),
    (
        "musicToast:NaN\nmusicToast:pause\nmusicFrequency:250\nfov:10.0\nmusicToast:10\nmusicToast:5\nfov:never\n",
        &[],
    ),
    (
        "musicFrequency:'pause'\nmusicFrequency:0.75//\nmusicFrequency:-0.5\nmusicFrequency:-0.5\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:\"constant\"\n",
        &[],
    ),
    (
        "musicFrequency:3\nmusicToast:5\nmusicToast:\" CONSTANT\"\nmusicFrequency:3\nmusicToast:10.0\nmusicToast:#\nmusicFrequency:5\nmusicFrequency:12\nmusicFrequency:\"\"\nmusicToast:0\nmusicToast:3\nfov:\"CONSTANT\"\n",
        &[],
    ),
    (
        "musicToast:[\"pause\"]\nmusicFrequency:0.4375\nmusicToast:FREQUENT\nfov:0.25\nmusicToast:DEFAULT\nmusicFrequency:CONSTANT\nmusicFrequency:\"FREQUENT\"\nmusicToast:[1]\nmusicToast:never\nmusicFrequency:pause_and_toast\nmusicToast:100\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:'FREQUENT'\nmusicFrequency:full\nmusicToast:never\nmusicFrequency:33\nmusicFrequency:FREQUENT\nfov:never\nfov:[\nmusicToast:\"pause_and_toast\"\nmusicToast:\" CONSTANT\"\n",
        &[("!abort", "fov")],
    ),
    (
        "musicFrequency:5\u{a0}\nmusicFrequency:110\nmusicToast:261\n",
        &[],
    ),
    (
        "fov:DEFAULT\nmusicToast:-Infinity\nmusicFrequency:\" CONSTANT\"\nfov:0.75 \nmusicToast:\"CONSTANT\"\nmusicToast:never\nmusicToast:'FREQUENT'\n",
        &[],
    ),
    (
        "fov:5/x\nmusicFrequency:pause_and_toast\nfov:pause_and_toast\nmusicFrequency:DEFAULT\nfov:\"never\"\nfov:1.0\nmusicToast:fast\nfov:1\n",
        &[("musicFrequency", "DEFAULT")],
    ),
    (
        "version:1935\nmusicToast:CONSTANT\nmusicFrequency:\"pause_and_toast\"\nmusicToast:\" CONSTANT\"\nmusicFrequency:0.75 \nfov:\"pause\" \nmusicFrequency:null\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:\"PAUSE\"\nmusicFrequency:261\nmusicFrequency:\"PAUSE\"\nmusicToast:\"constant\"\nmusicFrequency:'FREQUENT'\nfov:\"FREQUENT\"\nmusicFrequency:3\nfov:1.0\nmusicToast:3\nmusicToast:DEFAULT\nmusicToast:#\nmusicFrequency:\"pause\" \n",
        &[],
    ),
    (
        "musicFrequency:10\nmusicToast:\"PAUSE\"\nfov:0.0\n",
        &[],
    ),
    (
        "musicFrequency:6\nfov:\"CONSTANT\"\nmusicToast:\"fast\"\nmusicToast:32\nmusicFrequency:\"frequent\"\nmusicToast:261\nmusicToast:\"CONSTANT\"\nmusicFrequency:\"pause_and_toast\"\nfov:CONSTANT\nmusicFrequency:hotbar\nmusicFrequency:\"FREQUENT\"\nmusicFrequency:\"never\n",
        &[("!abort", "musicFrequency")],
    ),
    (
        "version:4000\nmusicFrequency:DEFAULT\nmusicFrequency:\"CONSTANT\"\nmusicFrequency:0.25\nmusicToast:\"true\"\nmusicToast:\"0.5\"\nmusicToast:\"constant\"\n",
        &[],
    ),
    (
        "musicFrequency:2147483648\nmusicToast:[\"pause\"]\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:\"default\"\nmusicFrequency:33\nfov:1.0\nmusicToast:\"pause\" \nmusicFrequency:260\nmusicFrequency:261\nmusicFrequency: 5 \nfov:[\"pause\"]\nmusicToast:\"crosshair\"\n",
        &[],
    ),
    (
        "musicFrequency:fast\nmusicFrequency:10\nmusicFrequency:3\nfov:minimal\nmusicToast:[\"pause\"]\nfov:\"FREQUENT\"\nmusicToast:\"PAUSE\"\nmusicFrequency:\"pause\"\n",
        &[],
    ),
    (
        "musicFrequency:110\nmusicToast:\"default\"\nmusicFrequency:\"PAUSE\"\nmusicFrequency:32\nmusicFrequency:0.25\nmusicFrequency:0.25\nmusicFrequency:0.6\nmusicFrequency:FREQUENT\nmusicToast:100\nfov:2\n",
        &[("musicFrequency", "FREQUENT")],
    ),
    (
        "musicToast:'pause'\nmusicToast:\"constant\"\nmusicToast:\"constant\"\nmusicToast:\"decreased\"\nmusicFrequency:FREQUENT\nmusicToast:left\nmusicToast:\"Never\"\nfov:\"pause\" \n",
        &[("musicFrequency", "FREQUENT")],
    ),
    (
        "version:4651\nmusicToast:\"pause\"\nmusicFrequency:1.0\nmusicFrequency:0.009\nmusicFrequency:[a]\nmusicToast:\"pause_and_toast\"\nfov:0.5\nmusicFrequency:\"default\"\nmusicFrequency:100\nmusicToast:0x10\nmusicToast:9999999999\nfov:\"DEFAULT\"\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:-1\nfov:260\nfov:graphics\nmusicToast:100\nmusicToast:-1\nfov:pause\nmusicFrequency: 5 \nfov:fancy\nmusicToast:pause_and_toast\nmusicFrequency:'FREQUENT'\n",
        &[("musicToast", "pause_and_toast"), ("musicFrequency", "FREQUENT")],
    ),
    (
        "musicToast:0\n",
        &[],
    ),
    (
        "version:4671\nmusicFrequency:261\nmusicToast:120\nmusicFrequency:\"pause\" \nmusicFrequency:0.5\nmusicToast:-1\nmusicToast:\"DEFAULT\"\n",
        &[],
    ),
    (
        "musicFrequency:left\nmusicFrequency:-0.5\nmusicToast:120\nmusicToast:[]\nmusicFrequency:2147483648\nfov:\"FREQUENT\"\nmusicToast:\"constant\"\nmusicToast:\"default\"\n",
        &[],
    ),
    (
        "fov:-Infinity\nfov:\"Never\"\nfov:\"Never\"\nmusicFrequency:\"default\"\nmusicToast:100\nmusicFrequency:0x10\nmusicFrequency:32\nmusicFrequency:pause_and_toast\nmusicFrequency:16\nmusicToast:\"FREQUENT\"\n",
        &[],
    ),
    (
        "version:4651\nfov:\"system\"\nfov:hidden\nmusicToast:\"pause\"\nfov:FREQUENT\nfov:\"never\nmusicFrequency:\"pause\"\nmusicFrequency:CONSTANT\n",
        &[("!abort", "fov")],
    ),
    (
        "version:4671\nmusicFrequency:\"default\"\nfov:[a]\nmusicFrequency:pause\nmusicToast:\"off\"\nmusicFrequency:100\nmusicFrequency:0.1\nfov:1\n",
        &[],
    ),
    (
        "musicToast:0.0\nmusicToast:-0\nmusicToast:left\nmusicToast:10.5\nmusicFrequency:\"CONSTANT\"\nmusicFrequency:2147483648\nfov:\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:pause\nfov:\"never\nmusicFrequency:2\nmusicToast:7\nmusicFrequency:\"CONSTANT\"\nmusicFrequency:1\n",
        &[("!abort", "fov")],
    ),
    (
        "version:4671\nfov:CONSTANT\n",
        &[],
    ),
    (
        "musicToast:'pause'\n",
        &[("musicToast", "pause")],
    ),
    (
        "musicToast:\"PAUSE\"\nmusicFrequency:10\nfov:\"never\nmusicFrequency:pause\nfov:DEFAULT\nmusicFrequency:0.75 \nmusicFrequency:\"DEFAULT\"\nmusicFrequency:-1\n",
        &[],
    ),
    (
        "version:4000\nmusicFrequency:\"left\"\nmusicToast:1;2\nfov:\"CONSTANT\"\nmusicFrequency:\"pause\"\n",
        &[("!abort", "musicToast")],
    ),
    (
        "musicToast: \nmusicFrequency:33\nmusicToast:\"pause\" \nfov:\"default\"\nmusicToast:CONSTANT\nmusicFrequency:1\nmusicFrequency:0.5\nmusicFrequency:\"FREQUENT\"\n",
        &[("musicFrequency", "FREQUENT")],
    ),
    (
        "musicFrequency:12.7\nmusicFrequency:\"pause_and_toast\"\nmusicToast:0.0\nmusicToast:1e400\nfov:FREQUENT\nmusicToast:never\nmusicFrequency:261\nfov:01\n",
        &[("musicToast", "never")],
    ),
    (
        "musicFrequency:DEFAULT\nmusicToast:pause_and_toast\nmusicFrequency:0.0\nmusicToast:pause\nfov:\"left\"\nmusicToast:12\n",
        &[],
    ),
    (
        "version:4671\nmusicToast:FREQUENT\nmusicToast:16\nmusicFrequency:pause_and_toast\nmusicToast:16\nmusicFrequency:DEFAULT\nmusicFrequency:0.009\nmusicFrequency:8\n",
        &[],
    ),
    (
        "fov:crosshair\n",
        &[],
    ),
    (
        "musicToast:\"never\nmusicFrequency:1\nmusicFrequency:Infinity\nmusicFrequency:0.1\n",
        &[("!abort", "musicToast")],
    ),
    (
        "version:4671\nfov:\"DEFAULT\"\nfov:\"pause\"\nmusicFrequency:\" CONSTANT\"\nmusicToast:'FREQUENT'\nmusicFrequency:\" CONSTANT\"\n",
        &[],
    ),
    (
        "musicFrequency:1.25\nmusicToast:-0\nmusicToast:0.5\nmusicFrequency:/*c*/0.75\nmusicFrequency:261\nmusicToast:\"frequent\"\nmusicFrequency:11\nmusicFrequency:\"DEFAULT\"\n",
        &[("musicFrequency", "DEFAULT")],
    ),
    (
        "version:1935\nmusicFrequency:.5\nmusicFrequency:pause\nmusicFrequency:01\nmusicToast:\"FREQUENT\"\nmusicFrequency:1.0\nmusicToast:[]\n",
        &[],
    ),
    (
        "version:4000\nmusicFrequency:DEFAULT\nmusicToast:\"minimal\"\nmusicToast:\"fast\"\nmusicFrequency:CONSTANT\nfov:0.01\nfov:0.4375\n",
        &[("musicFrequency", "CONSTANT")],
    ),
    (
        "musicToast:\"never\"\nfov:\"Never\"\nmusicFrequency:\"pause_and_toast\"\nmusicFrequency:\"pause\"\nmusicToast:1\nfov:left\nmusicToast:\"left\"\nmusicToast:1e1\nmusicFrequency:2\nfov:260\n",
        &[],
    ),
    (
        "version:4650\nfov:\"left\nfov:\"CONSTANT\"\nmusicFrequency:\"pause\"\nmusicToast:-0.5\nmusicToast:FREQUENT\nmusicToast:260\nfov:\"default\"\nmusicToast:\"pause\"\n",
        &[("musicToast", "pause")],
    ),
    (
        "version:4671\nmusicFrequency:\"frequent\"\nmusicToast:\"pause\" \nfov:3\nfov:true\nmusicFrequency:-0\nfov:5\nmusicToast:100\nmusicToast:\"pause_and_toast\"\n",
        &[("musicToast", "pause_and_toast")],
    ),
    (
        "version:2555\nmusicToast:\"pause\"\n",
        &[("musicToast", "pause")],
    ),
];
