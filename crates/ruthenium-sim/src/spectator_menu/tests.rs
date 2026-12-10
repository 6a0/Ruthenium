//! The menu against 26.3's own classes (`SpectatorMenuGolden.java` in the research
//! tools: `SpectatorGui`, `SpectatorMenu` and the categories driven headless), and the
//! rules one by one.

use std::time::{Duration, Instant};

use super::*;

/// The golden generator: a 64-bit LCG, `(state >>> 33) % n`.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        (self.next() >> 33) % n
    }
}

/// FNV-1a over the lines, each with its newline.
#[derive(Default)]
struct Lines {
    hash: Option<u64>,
    all: Vec<String>,
}

impl Lines {
    fn out(&mut self, line: String) {
        let mut h = self.hash.unwrap_or(0xcbf2_9ce4_8422_2325);
        for b in line.bytes().chain(*b"\n") {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        self.hash = Some(h);
        self.all.push(line);
    }
}

/// `UUID.toString`.
fn uuid_text(id: u128) -> String {
    let h = format!("{id:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

/// How the golden tool writes a text: a translation's key after #, else the words.
fn text(tag: &Tag) -> String {
    match tag {
        Tag::String(s) => s.clone(),
        Tag::Compound(c) => match c.get("translate") {
            Some(Tag::String(key)) => format!("#{key}"),
            _ => panic!("{tag:?}"),
        },
        _ => panic!("{tag:?}"),
    }
}

fn kind(item: SpectatorItem<'_>) -> String {
    let e = if item.enabled() { "+" } else { "-" };
    match item {
        SpectatorItem::Empty => "empty".into(),
        SpectatorItem::Player(_) => format!("player:{}{e}", text(&item.name())),
        SpectatorItem::TeleportToPlayer { .. } => format!("tp_player{e}"),
        SpectatorItem::TeleportToTeam { .. } => format!("tp_team{e}"),
        SpectatorItem::Close => format!("close{e}"),
        SpectatorItem::ScrollLeft => format!("left{e}"),
        SpectatorItem::ScrollRight { .. } => format!("right{e}"),
        SpectatorItem::Team(_) => format!("team:{}{e}", text(&item.name())),
    }
}

fn state(gui: &SpectatorGui) -> String {
    let Some(m) = gui.menu() else {
        return "closed".into();
    };
    let cat = match m.category {
        Category::Root => "root",
        Category::Teams => "teams",
        Category::Players(_) => "players",
    };
    let items: Vec<String> = (0..9).map(|i| kind(m.item(i))).collect();
    format!(
        "{cat} page={} sel={} [{}] {}",
        m.page(),
        m.selected_slot(),
        items.join(" "),
        text(&m.line())
    )
}

fn player(id: u128, name: &str, mode: i32) -> SpectatorPlayer {
    SpectatorPlayer {
        id,
        name: Arc::new(Tag::String(name.into())),
        game_mode: mode,
        textures: None,
    }
}

/// One case of `SpectatorMenuGolden menu`.
fn menu_case(seed: u64) -> Lines {
    let mut r = Lcg(seed);
    let mut lines = Lines::default();
    let n = r.below(21) as usize;
    let mut players: Vec<SpectatorPlayer> = Vec::new();
    for i in 0..n {
        let (mut msb, lsb) = (r.next(), r.next());
        if i > 0 && r.below(5) == 0 {
            msb = (players[r.below(i as u64) as usize].id >> 64) as u64;
        }
        let id = u128::from(msb) << 64 | u128::from(lsb);
        let mode = r.below(4) as i32;
        players.push(player(id, &format!("P{i}"), mode));
    }
    let t = r.below(5);
    let mut teams: Vec<Vec<String>> = Vec::new();
    for k in 0..t {
        let mut members = vec![format!("t{k}")];
        for i in 0..n {
            if r.below(3) == 0 {
                members.push(format!("P{i}"));
            }
        }
        if r.below(2) == 0 {
            members.push(format!("Ghost{k}"));
        }
        teams.push(members);
    }
    let open = |players: &[SpectatorPlayer]| {
        let teams = teams
            .iter()
            .filter_map(|t| {
                let members: Vec<_> = t[1..]
                    .iter()
                    .filter_map(|name| players.iter().find(|p| text(&p.name) == *name))
                    .filter(|p| p.enabled())
                    .cloned()
                    .collect();
                (!members.is_empty()).then(|| SpectatorTeam {
                    name: t[0].clone(),
                    display_name: Arc::new(Tag::String(format!("Team {}", t[0]))),
                    colour: None,
                    players: members,
                    icon: 0,
                })
            })
            .collect();
        SpectatorMenu::new(players, teams)
    };
    let mut gui = SpectatorGui::default();
    let now = Instant::now();
    lines.out(format!("players {n} teams {t}"));
    for _ in 0..90 {
        let roll = r.below(100);
        let mut ev;
        if roll < 70 {
            let action = roll >= 55;
            let slot = if action { -2 } else { r.below(9) as i32 };
            ev = if action {
                "action".to_string()
            } else {
                format!("key {slot}")
            };
            let teleport = if action {
                gui.on_hotbar_action_key_pressed(now, |_| open(&players))
            } else {
                gui.on_hotbar_selected(slot, now, |_| open(&players))
            };
            if let Some(id) = teleport {
                ev += &format!(" teleport {}", uuid_text(id));
            }
        } else if roll < 85 {
            let wheel = if r.below(2) == 0 { 1 } else { -1 };
            ev = format!("wheel {wheel}");
            gui.on_mouse_scrolled(-wheel, now);
        } else if roll < 95 {
            if n == 0 {
                ev = "nothing".into();
            } else {
                let (i, mode) = (r.below(n as u64) as usize, r.below(4) as i32);
                players[i].game_mode = mode;
                ev = format!("mode P{i} {mode}");
                let live = players.clone();
                gui.refresh(|id| live.iter().find(|p| p.id == id).map(|p| p.game_mode));
            }
        } else {
            ev = "faded".into();
            gui.frame(now + Duration::from_secs(8));
        }
        lines.out(format!("{ev} -> {}", state(&gui)));
    }
    lines
}

/// One case of `SpectatorMenuGolden teams`.
fn teams_case(seed: u64) -> Lines {
    let mut r = Lcg(seed);
    let mut lines = Lines::default();
    let size = 10 + r.below(120);
    let mut pool = Vec::new();
    for _ in 0..size {
        let len = 1 + r.below(8);
        let mut name = String::new();
        for _ in 0..len {
            let c = if r.below(3) == 0 {
                b'A' as u64 + r.below(26)
            } else if r.below(5) == 0 {
                0xe9 + r.below(3)
            } else {
                b'a' as u64 + r.below(26)
            };
            name.push(char::from_u32(c as u32).unwrap());
        }
        pool.push(name);
    }
    lines.out(format!("pool {size}"));
    let mut order = TeamOrder::default();
    let mut held = std::collections::HashSet::new();
    for step in 0..160 {
        let adding = if step < 80 {
            r.below(10) < 8
        } else {
            r.below(10) < 2
        };
        let name = pool[r.below(size) as usize].clone();
        if adding {
            order.put(&name);
            held.insert(name.clone());
        } else if held.remove(&name) {
            order.remove(&name);
        }
        let mut line = format!("{}{name} ->", if adding { "+" } else { "-" });
        for team in order.iter() {
            line.push(' ');
            line.push_str(team);
        }
        lines.out(line);
    }
    lines
}

/// FNV-1a of each case's lines, as 26.3's classes give them (400 cases of 90 steps).
const MENU: [u64; 400] = [
    0x738AEE07A207E4FD,
    0xB1521670BB62C6DE,
    0xAE2E534CADB65810,
    0x60CE4F76FE4E523F,
    0x8B05BAB99681AA80,
    0x7A1B022EC82CE788,
    0x8B23BA1562730414,
    0x686AECA59B9796F3,
    0x6ED70B8C8F226048,
    0x13755005AE426C8C,
    0xDDFBEBB9EEFD87F4,
    0x667FFCC3035660B2,
    0xD1D2973048441C9D,
    0x8A3762A83083B0B3,
    0xEC10B23FAAF51A97,
    0x25C21F2C619414CA,
    0x0B60E008D208B200,
    0xB5602C8EE1040803,
    0x8BA9705B7B13D290,
    0xA1BAA85B25AF531A,
    0xEAE6C584311DCF87,
    0x494E6863E4DF2C7B,
    0xB499637B035ABBB0,
    0x437DF5B50E5ED273,
    0x0FEDF22E009A021A,
    0xEF89450E839F5B9D,
    0x503BEC50221C94E0,
    0x0C18A2C27E5D52CD,
    0x86572EFBDC6C8F82,
    0x1467D784E1C9073C,
    0x8A62CE37D9BBAA4A,
    0x673798345EC2DE95,
    0x4B2E9C8946403985,
    0x77FC7885A89E67DC,
    0xE6E2B9D0A3F5ABC5,
    0x8CAF0B380B194784,
    0xA7AD32C31E2955EF,
    0x3AD24C60FFDC95EA,
    0x642EBE3841DC2295,
    0x060F49742D14D357,
    0x41F753F49DDB5227,
    0x3EBCF83BB067FAD9,
    0x610259E8F7BA71DE,
    0xD045D64D243C1E2A,
    0x3411F9054AEDBDCE,
    0x85A6B7AFF24B307E,
    0x63AF6505D5A4F2AB,
    0xB598C592C290FDE6,
    0x5A69F198230C57C6,
    0x4877DE929268A6AD,
    0x1D3A180BEBCDD27A,
    0x05AEC3A27D4E9A0D,
    0xA78D1BC644E24077,
    0xFDE6A131B0F4D025,
    0x3BB688DC1045A333,
    0xC790383B16F047A0,
    0x3FEAC1556E38241B,
    0xBF5287CC81CF6798,
    0x9869B044CF36A26F,
    0xFD1FB78C12D74792,
    0x58C4AB8BBB6AB46D,
    0xE886DD1F0B4DA4B1,
    0x7CA48274571A4879,
    0xD9BF60B58249E764,
    0x3D49A32E89B1462A,
    0xB1FC3375814EBDDE,
    0xA37D341D99B51D3E,
    0xCD60955ADEE787A5,
    0x229B15AFC6F66CBA,
    0x97F6996AFD571900,
    0x3A526E739F3F4C56,
    0x32EF80C1961A0AB9,
    0x586CA561B30E1AB7,
    0xC3DCE154EFF3D1FE,
    0xC6A1967AF92E03B4,
    0xA787D639F26CF467,
    0x0BE800B93E4BC959,
    0x74E92357DC1ED637,
    0x852C888C71EB8E0E,
    0x74F96C46D44547BE,
    0x1E84D823D90EA8B6,
    0x60E368E0CCF289FE,
    0x58AB6808131334B6,
    0x59D3B880EDDD3CF1,
    0x93AC3D6A3AA55A82,
    0x914BF6A93BAB1105,
    0xF7E87FC17D1F8EE0,
    0x21817BA101482A9C,
    0x74440E408192ECE7,
    0xF6B02CDD97715B0D,
    0x70078FFB58B806B7,
    0x809754F66F7C53D0,
    0x59A93202232E6D18,
    0x58D73E02D8F0261E,
    0x1C1C1CCBD153F7B0,
    0xC1B328BDF41F5FC2,
    0x300DD0A26FE14E9B,
    0x3B2196CC1EEC7A00,
    0x30A2095CB32E411C,
    0x71A3AFE827A4D511,
    0xA3149E55CD44B438,
    0x7BE934DD7052834F,
    0xA5150A90994A2F22,
    0x2F2B63A2E28C622A,
    0x961DBE193FC1EB28,
    0x4B887BE7F0B8C507,
    0x855B5F16595EB0C2,
    0x33FB5498A85BF3F3,
    0xC4A7048CE2C70E24,
    0xA381BCE34231493B,
    0x62615B260388E305,
    0xD370453B5449093A,
    0x61D59234E642009E,
    0x6891080C12D3C418,
    0x2C147715AF4D4813,
    0x767164D437969117,
    0xFE9F87D5F35E9517,
    0x11B7F916F9572BA0,
    0xE9C3428BE7D4B0FF,
    0x1AB9AE64C89B2261,
    0x678900B42C79AB06,
    0xBBDF9C3769BD7E78,
    0x916F5DF0FC9CB6EB,
    0x9F6B3B281D22A601,
    0x815B874CC8B5757E,
    0xB84DA387E23F33A7,
    0x76DFC64F126339A9,
    0x4F59EBC96DE80001,
    0x5B8B1D5D60966E91,
    0x9F2D71DCE75AA75D,
    0x6D430A1D56A3BFA3,
    0xAC42E065F48B5BA6,
    0x2B35F95C3505B93D,
    0x6FF69D7F38D68793,
    0xA30DEC906C72507A,
    0xA9EFC29756D3044F,
    0xB65BFBF3741A1BD2,
    0x5AA0F846683D1535,
    0x33BC365A0E5D3E26,
    0xFA00B4CDB10B2B67,
    0xFD8DDF59615D215D,
    0xACD02D6BD3764F61,
    0x61553F2F826981DC,
    0x0947235E469E913A,
    0x34CC0488D54321AB,
    0x81F4B3636D74654A,
    0xF2CB512E290AB0B6,
    0xA6FB46A378690E38,
    0x31382C9C580F9D38,
    0xA3BC05F88E6EF4D1,
    0x07D818CF47C94C7C,
    0x6D96E0B2D517D901,
    0x23C882B3DEDF9BFA,
    0xCC072845A6734FFD,
    0x32C918D3AA907091,
    0x7D4FC1FAB4AF0BBD,
    0x07D9DB98D0ADF1E1,
    0x25CD0DE26C15D19F,
    0xE562FCFF48013AEA,
    0x15CCB887F701DB53,
    0x1809C7817E363CB8,
    0x53344240A4745AB3,
    0x361827E616711797,
    0xC4DD1B00EDDB0479,
    0x73E1904CCF4171C4,
    0xB570D50F4D2AF5D8,
    0x7FD8E635F26E6608,
    0x76667F82EF653DFD,
    0x82223E450E06D017,
    0xB5CCB4B458815212,
    0xD3F1FFCD879C8A86,
    0x71F92790D92634DF,
    0x4EA4634403AFD41F,
    0xC1457C76F938BD20,
    0x67ACAF823B73D1DD,
    0x364D40E20F201BB3,
    0x42A6906935B5554A,
    0x4046AB58C7A244BB,
    0x03038D34AE6A4F90,
    0xBB50609FA7288145,
    0x0960402BE55AFCB8,
    0x39527C9B6F7F5DBD,
    0xC01FD95A59083A30,
    0x3CAF37E317ED9C15,
    0xB5AFC9E20B758A3A,
    0x7FFEA934A09F9624,
    0xD0C615676B712913,
    0x0B381E078A1BB931,
    0xBDAB4FCC28002FF1,
    0x271EDA40BC4DE83B,
    0x879877206BAAFFD1,
    0xF0D5B9367A2711D5,
    0xD62D2BFAC70F09B9,
    0x5BAA65C5C7E219C7,
    0x7621FC54951F2E82,
    0x3DB4FD7500AB8F7A,
    0xACBECA326B27D79D,
    0x7D3543669E81D2FC,
    0x305C1AF44BFE0D5E,
    0xB0EA8DAF4B39760E,
    0xB88F5390DDFF412A,
    0x8BC9D242006FA80B,
    0x1575ADE73967BA9F,
    0x8918729A7C0FA36D,
    0x5B8CE6326C0C3330,
    0x8B2DFBCF16B72F51,
    0x4B15FC72FE773063,
    0xD8C1772923873660,
    0xB30ED174E6D8029F,
    0x98CCA907F6C7C3BB,
    0x153C11A703D680D6,
    0x3EDDF884BAEA1C8B,
    0x1E8EA38624F20D8A,
    0xF3BDDB22A1ECCCA6,
    0x0B21DA8595591823,
    0x87B31EF853F20B02,
    0x9A4EDE98CEA7D728,
    0x809D95D31527D957,
    0x07D9B40828E6D4CB,
    0x29266C7ADCE15DD2,
    0x50FCD39FD1CE3AA7,
    0xAF306137D8C9184A,
    0x16FB11C2DA64AA91,
    0x83038B3277FFBE96,
    0x49A95907632910A2,
    0x63B72D7254325520,
    0x28D271BF016389C8,
    0x7E96B22AA7E46C4B,
    0x1A6B47BDFB5F6764,
    0x09774502401CE769,
    0x2484924910E33CFB,
    0x163CED1EC5BDE7FA,
    0x8846C3BF147CC8E1,
    0x4153AC2778F1C59B,
    0x9198748F0982F33D,
    0xCC1011ED45B94E73,
    0xF7955A5CACE84842,
    0x175867DBE642920F,
    0x8D4EB0EF642B1587,
    0xBAD922240D32A8CE,
    0xFA2EEF178C6F41C7,
    0xB2DF68338C7C052A,
    0xB770E5B82439C937,
    0xFB925D3C112B0507,
    0x61DC815DD640C1CF,
    0x2E6F9FB039339342,
    0x33036F4FC7F5C55F,
    0x52BF231758560C9A,
    0x83B1BA795776F3DD,
    0xFE326A0FEC6EB3BF,
    0x92F72C1F47381FF4,
    0x2273F6702F96965F,
    0x0A1F0756B82B57DD,
    0xE67A41CE4494E9ED,
    0xD559983BC1D52884,
    0x3EA1EBF2622A5A74,
    0x39166AEFF6B8650C,
    0x98B462EA4CCE3547,
    0x9E453E78F2D2E59A,
    0x094D732672E8231C,
    0x83C79C2C039C704E,
    0x5B1E28CAB4C27EE0,
    0x5E3D9B91AF7A7886,
    0xE0A8EAD117A4B5D8,
    0xB13D471DC1A6231E,
    0x428E418F8107CB89,
    0x68D6A75FDBA2B8E7,
    0x216F76D99CBA114D,
    0xC0DBC781C399BFF6,
    0xA55D2B8F9B999FBA,
    0x3576E52A1E55926A,
    0x4880F3C105081327,
    0x53E40B0E472E197E,
    0xD3B9890B0A5AAC18,
    0xA6CD39DED6997571,
    0xF47F9D7EDE256D9D,
    0xA41363C34BCC8B88,
    0xC6E5AB1371A36656,
    0xCA651AE024C5B2EB,
    0xFDF4277A234B98AA,
    0x01B9A4FF1FD50779,
    0x011F2AA3CC426EE3,
    0x0BA553866D8F21CE,
    0xCEB7C84020CB6F0F,
    0xFF69EC79C9A8046F,
    0xEEBCAD54718E9381,
    0xB136A471508E32B5,
    0xC24EC1A0D2757EB0,
    0x7CEFC2EF31FC5BC1,
    0x4D4291C7D43FC6A0,
    0x5D29E07988CB76B3,
    0x1D10A57EF993F9FB,
    0x98527ADB43FB4A6A,
    0x113F62470F216171,
    0xED3DE393F7C1B3CD,
    0xD9107F23EFC45867,
    0xB11C6584103D9BD1,
    0x544C856F1746047D,
    0x3CC8C5E5643E5D30,
    0xA9E14AF1C588D693,
    0xC62014328CC280F0,
    0xE9E1F5F3BB6A2995,
    0xC28DAF09D3D0865B,
    0xC8450EEAB87A9794,
    0x3761ADCA53682389,
    0x4D08AFE5FEE1934C,
    0x398A6BE4A58042CF,
    0xF7F3A173645409A8,
    0x200AC2D68CE32BEF,
    0x3572925C6B3DBA0F,
    0x9799DD13A5EC9B75,
    0xFA3C642F0F09482F,
    0x63A11F481C505898,
    0x19F7F3564F7AE4DE,
    0xC839B56E50D0B463,
    0xF127A68C79ECAFA8,
    0x8F5B9B7856B04136,
    0x26C00E70065BA48E,
    0x414E821658F14E2D,
    0xF5800CC217F4B8C0,
    0x4694F5813A2C1C03,
    0xD4BD64C68B5C054E,
    0x342ED6EB80491E3F,
    0xA6F3D7C61819EEF0,
    0x70CCBA50E9EC5D84,
    0x2F6EEFA7970B9666,
    0x68697C775D2F591E,
    0x9BA951EB08BFEA4B,
    0x6104E348A3D8C280,
    0x8C7352D8D683C6CE,
    0x04260C6614DCA045,
    0x5F36E91E73D1FEEB,
    0xC12E3573AB33A051,
    0x5E711F3EC4C1F9F0,
    0x38AAE1F042633159,
    0x831E61DA89A0661B,
    0xD85337B12FF12B21,
    0xBA8F9B555C9C2D55,
    0x4A6AD00E6D3DB754,
    0x4526FD477D9F4393,
    0x6B6571AAD8A746C0,
    0xF1CCF702832E4178,
    0x25C44672605F0E19,
    0x3CD961F1EC43D515,
    0xF3FA140DE0B30EE4,
    0x68A4898B05802825,
    0xB11EEB85A64FBD44,
    0x1ECDEF789995DE4A,
    0x5BEC044D07D5D68A,
    0xDC2CE1A86ED748EB,
    0xBCE64188E48DF58D,
    0xCB6D48FB48AFBD8E,
    0x70277ED1ACE14607,
    0xAFDB5A1CCAF4F05D,
    0x790B31CE824C7E8A,
    0xE076DE9E8A94906A,
    0x2ABF6394947DC546,
    0x30C4613E0E4E25FC,
    0x20862B71E8D6AC19,
    0xA9C56987508F5A66,
    0x2945322847F62FC5,
    0x7DFEB92F8FDC8D8F,
    0xD512BE9748F88F7C,
    0x69848DEE785AEB3E,
    0xEB3A78030BEF2EC5,
    0xA09C25BCEFDE5469,
    0x217D193674ABC2D6,
    0x8968ADF66C792FED,
    0x7D0606E8AB0A777E,
    0xFA4FCF38B13BD826,
    0x1227365BA8D79F8A,
    0xE7E014CAF1AF184C,
    0x5B609CC7C89627E7,
    0x83489B6F878B623F,
    0x4465B02DB0A394B1,
    0xBE2EB920BA77562E,
    0x1F1C0D3BC155B6AB,
    0x647589DDBF578ECE,
    0x0AF55DC17D2C78FE,
    0xEE792BB03A64CA6E,
    0x6E1F79CFCC9C87F5,
    0x5C157E0E9F4C0C7A,
    0x6CCDA2AFCA9B206D,
    0x3975C20F08B598E0,
    0xFF667F0410EC88F6,
    0x38861BE402326E78,
    0x854694091F4114BE,
    0x54D7C07F1205B628,
    0xF4474EB0CE96B242,
    0x5DF34136BB9FD88A,
    0x8D2B420F044890D4,
    0x71D9AE930727DE31,
    0x7A79E44628B2A9E8,
    0x54617A8C662B1FDF,
    0xAD67B19A9B72536A,
    0x8F2704DC549B3443,
    0x74202DE314044443,
    0xB71FE47C61B8B6CF,
    0x86D4488A833A4284,
    0x87D6637772F1CBBC,
];

/// The same of the scoreboard's team order (200 cases of 160 puts and removes).
const TEAMS: [u64; 200] = [
    0xCFBC892938B7B78A,
    0x262F38AE16BF323B,
    0x9EF2720DD5B6DC00,
    0x95B55781DAA051A3,
    0xA6B9A084DB545F41,
    0x6005EFD6A2CD974A,
    0xA56964A9748EC0FD,
    0x92DEB3301162E12D,
    0xE6EB52024B00F734,
    0x7A11E59B5A17AF2E,
    0xF48353C78E43CFCB,
    0x5BB0E0481C59D1D1,
    0x878AA8F07D28AABE,
    0xF79E4B00474B2F2C,
    0x0FF269FDD6A549D6,
    0xB7DD374D5873728A,
    0xF8200E91DD3617D4,
    0x9D89512F7A967FE5,
    0xCA2C20E3C2B52A3E,
    0x7DAD345CF796E622,
    0x933FB05AF7C57518,
    0x869C83D76E6E0B7E,
    0x84B0ADC61CE4DC2A,
    0x9652D3BFD876E81B,
    0x2DC9F8258A10B111,
    0x45E5BC57282D4510,
    0x9FCF5A702D069D68,
    0xE1DDAA70C717D47E,
    0xEC7FB1562C157538,
    0x998F217E1595909A,
    0xEE1D92D1F1257CAB,
    0x1829097CB798F255,
    0x52F70C2CC47CF892,
    0x6BF214C708BD56C1,
    0xAA2F90BEB61AD2D5,
    0x9B645B26C09C1142,
    0xAF61D384642CDF2E,
    0x368144711645BB3E,
    0x0DEFE9FA409C6BF4,
    0x2D701A0888332FCB,
    0xE266B723AC60408A,
    0xDDCAACE45934FD11,
    0x9791E726EB47BAED,
    0x8741D8B84652BE79,
    0x0BB6212211DCD894,
    0xB16B4FA32B60F58F,
    0x318E379F12639F81,
    0xE7ADCA74B89FA45F,
    0xA4EA58F503FC8533,
    0x50D0F36CD1B67C41,
    0xBBD51653C1D07727,
    0xC0A133C0E147D809,
    0xE702AD29DA21BCE4,
    0x1F679DCC0488A024,
    0x357ED79EDAADEA21,
    0x59F545F4F8B75119,
    0xB40B4C6B6BBF4215,
    0x54FBB0EC0A2763C2,
    0xD8D2E891E94C9BE1,
    0x3571DB35440C6196,
    0x1B1C6C4ADB7F2F5C,
    0x43D93EC2E4B352EC,
    0x632EAF5A2F0B0202,
    0x483C820FCD37B39A,
    0x8AF98F6157A52D12,
    0x576D797E8101C86B,
    0xD9725F44BB8DF178,
    0x019253B02F1A906B,
    0x7C2E53B1BD6E72E3,
    0xBDA10BDBE83E8BB3,
    0xF5CFCF335C3C680A,
    0x4793E927F2EDC87B,
    0xF2736BDEFE34BFDE,
    0x0B6A4DE106AE145A,
    0x3B9EB771FC856721,
    0xF0968820D46BCF8B,
    0xEB3FB04F3845A495,
    0x8402079CBEE0CCC6,
    0x0E57EE08592F5AC1,
    0x3A450F4B162B36E2,
    0x3474BD70DD0CF02B,
    0x6BBC07E087DBA588,
    0x050FDD49232F6A19,
    0xDE92EA3581C10C5F,
    0x413FCD07D55887CA,
    0x8B0A79CF97F39701,
    0x9C2C8B16EB53F5EE,
    0xC18376ED1A7A6963,
    0x450C78AEE40F5357,
    0x80B79A9A8C86B607,
    0xAC90ADFFEDAA4E9E,
    0x89A0B98BB3D55704,
    0x279C4BCD7D0C9BE3,
    0xD573033AD612B1C7,
    0xA8913079AB4E387A,
    0xC27C6178A73897A1,
    0x9C30ECC2D394D77F,
    0xE8231E5522A5B74D,
    0x551D9E5535DF12A7,
    0x81DB95164873C0B7,
    0xFC55E8BE5065BED9,
    0x6611AED0CFE51B99,
    0xEA2344F64BA3C7D8,
    0xB347E6802DFB6E40,
    0xD29F23CB0A97771C,
    0x8C8D3020E93B0AEA,
    0x10806C2C54341487,
    0x43CA60A8DF43841A,
    0x2495F55A36393898,
    0x2210C9B88499DFD1,
    0x815DAAB8F708E8C1,
    0x429BAA76876821D7,
    0xE37FD118A6B2F84F,
    0x25AB7D1C16446092,
    0x17907535DA6F8CB9,
    0xE4E34753D026760A,
    0xC6B7DB9374D220B0,
    0x66E84B74CD463E1B,
    0x27165132CBAE1E26,
    0x4873291FE6784496,
    0x061FA66654907ABF,
    0x4E8CFBC760A5AFEC,
    0x26703C324D6A44D2,
    0x396DC59A31600DA3,
    0x0473324091E70EA9,
    0xB54B84AF465837B8,
    0x972061BBD6575A61,
    0x7A9DE7843ACA23E4,
    0xF73CE62F7F1A0608,
    0x0C88916BB968F3FB,
    0x1A361B63E4EF0653,
    0x671B589E3B220A84,
    0x41055674FB7A9DD6,
    0xD37B69D00DF617C7,
    0xED004C3029F7C19F,
    0x451F0441B113F5CC,
    0x04B8C5E3A2C0F447,
    0x8678F42718785564,
    0x4DD9D93F93235D44,
    0xCF1BFFA7B9929A63,
    0xD3F5B64CC3072010,
    0x32FDBC74A84476DA,
    0xDEAF2CE948F29A70,
    0xB24CBCEFD59783D0,
    0xBD487C30B1DE9623,
    0xFD339A3404643961,
    0x891E0BBA03C0C3B8,
    0x66CAABCEAA87FF9D,
    0x793DFCAE88BE26AB,
    0x2F4AFB535580EA50,
    0x027DF14670379A49,
    0x326060CAD621FE97,
    0x3BB0131FC0688E73,
    0xD534EA732EAA2819,
    0xA67BC70515F8A41D,
    0x95D40C40A820EAC4,
    0x085AD1DECAE6C5B9,
    0x4EDD2877B3017694,
    0x3AD4108BC4834FD3,
    0x3BB6E990538D9D67,
    0x0D2395A2F530EAC5,
    0xE9F15F44D406E097,
    0x15281950968E2072,
    0x4C8A7273A889581C,
    0xE1513D2A3DC0F4FF,
    0x8C1915C74712CA33,
    0xDB34C034570F3DA7,
    0x677DAF86E8D9E593,
    0x25C0F2D96DC38DDE,
    0xD25A1B2AE5A099E9,
    0xF4E3864F82FDA4CA,
    0x9FEE99D3EF55CF0C,
    0xAA8BEE26B01A1FED,
    0x398A93E8C9D53B23,
    0x584DC869D9BC9E8E,
    0x0F2FFE2630467EB8,
    0x7D7FB5001E18672F,
    0x19842C1BFD3154DF,
    0x790003989BB95CC5,
    0x7555A758AE554EEA,
    0xD1BF9BB93DBE1ADB,
    0x6C7EBC6E240B5F35,
    0xB37FA3E6EACEC99B,
    0xFDEAA0CECE18CB82,
    0xC0534B9E3321D1B7,
    0x1D4A12DD0154702F,
    0xE30B98099F08B19B,
    0xC30E64B97158C21E,
    0x06DCEAA8B0B8C80E,
    0xC424BF771CFE6F83,
    0x50BBC331FC62ACC9,
    0x9BEEF0CAE8E2A044,
    0x27FFEC2000565CCD,
    0x353C2CEC0455A6A1,
    0x25B82B63E4B23A90,
    0x3A85721CB1860C03,
    0xC26FD27B44EE5834,
    0xCC00EA6BFDE9B251,
    0xB027D50843F7D1AD,
    0x9849942A6BBF66AA,
];

#[test]
fn the_menu_goes_as_vanillas() {
    for (case, want) in MENU.iter().enumerate() {
        let lines = menu_case(case as u64);
        assert_eq!(
            lines.hash,
            Some(*want),
            "case {case} (SpectatorMenuGolden menu {case} prints it in full):\n{}",
            lines.all.join("\n")
        );
    }
}

#[test]
fn teams_are_listed_in_the_scoreboards_order() {
    for (case, want) in TEAMS.iter().enumerate() {
        let lines = teams_case(case as u64);
        assert_eq!(
            lines.hash,
            Some(*want),
            "case {case} (SpectatorMenuGolden teams {case} prints it in full):\n{}",
            lines.all.join("\n")
        );
    }
}

#[test]
fn ids_are_ordered_as_javas_signed_halves() {
    // A high half with its top bit set is a negative long: before the others.
    let negative = 0x8000_0000_0000_0000_0000_0000_0000_0000;
    assert_eq!(spectator_uuid_order(negative, 1), Ordering::Less);
    assert_eq!(spectator_uuid_order(1 << 64, 2), Ordering::Greater);
    assert_eq!(spectator_uuid_order(u64::MAX as u128, 1), Ordering::Less);
    assert_eq!(spectator_uuid_order(5, 5), Ordering::Equal);
}

#[test]
fn it_shows_for_three_seconds_and_is_gone_at_five() {
    let t = Instant::now();
    let at = |ms| spectator_alpha(Some(t), t + Duration::from_millis(ms));
    assert_eq!(
        [at(0), at(3000), at(4000), at(5000), at(9000)],
        [1.0, 1.0, 0.5, 0.0, 0.0]
    );
    assert_eq!(spectator_alpha(None, t), 0.0);
    // A frame of the HUD closes it once gone, and not before.
    let alex = [player(7, "Alex", 0)];
    let mut gui = SpectatorGui::default();
    gui.on_hotbar_selected(0, t, |_| SpectatorMenu::new(&alex, Vec::new()));
    gui.frame(t + Duration::from_millis(4999));
    assert!(gui.is_menu_active());
    gui.frame(t + Duration::from_millis(5000));
    assert!(!gui.is_menu_active() && gui.record(true).is_none());
    // The wheel opens nothing.
    gui.on_mouse_scrolled(1, t);
    assert!(!gui.is_menu_active());
}

#[test]
fn the_record_shows_the_page_and_live_game_modes() {
    let t = Instant::now();
    let players = [player(7, "Alex", 0), player(8, "Steve", 1)];
    let team = SpectatorTeam {
        name: "red".into(),
        display_name: Arc::new(Tag::String("Reds".into())),
        colour: Some(12),
        players: vec![players[1].clone()],
        icon: 0,
    };
    let mut gui = SpectatorGui::default();
    gui.on_hotbar_selected(0, t, |_| SpectatorMenu::new(&players, vec![team]));
    let root = gui.record(false).unwrap();
    assert_eq!(root.slots[0].icon, SpectatorIcon::TeleportToPlayer);
    assert_eq!(root.slots[1].icon, SpectatorIcon::TeleportToTeam);
    assert!(root.slots[0].enabled && root.slots[1].enabled && !root.line_shown);
    assert_eq!(root.slots[8].icon, SpectatorIcon::Close);
    assert_eq!(root.selected, NO_SELECTION);
    // The teams' page: a team's face and its colour (red, 0xFF5555).
    gui.on_hotbar_selected(1, t, |_| unreachable!());
    gui.on_hotbar_selected(1, t, |_| unreachable!());
    let teams = gui.record(true).unwrap();
    let SpectatorIcon::Team { colour, .. } = &teams.slots[0].icon else {
        panic!("{:?}", teams.slots[0]);
    };
    assert_eq!(*colour, Some(0xFF5555));
    assert_eq!(text(&teams.line), "#spectatorMenu.team_teleport.prompt");
    // Back, then the players: Steve turns spectator and can't be chosen any more.
    gui.on_hotbar_selected(8, t, |_| unreachable!());
    assert_eq!(gui.on_hotbar_selected(8, t, |_| unreachable!()), None);
    assert!(!gui.is_menu_active());
    gui.on_hotbar_action_key_pressed(t, |_| SpectatorMenu::new(&players, Vec::new()));
    gui.on_hotbar_selected(0, t, |_| unreachable!());
    gui.on_hotbar_selected(0, t, |_| unreachable!());
    gui.refresh(|id| (id == 8).then_some(3));
    let page = gui.record(true).unwrap();
    assert!(page.slots[0].enabled && !page.slots[1].enabled);
    assert_eq!(gui.on_hotbar_selected(1, t, |_| unreachable!()), None);
    assert_eq!(gui.on_hotbar_selected(1, t, |_| unreachable!()), None);
    assert_eq!(gui.on_hotbar_selected(0, t, |_| unreachable!()), None);
    assert_eq!(
        gui.on_hotbar_action_key_pressed(t, |_| unreachable!()),
        Some(7)
    );
}

/// The scoreboard's teams as the menu lists them: in its map's order through adds and
/// removals, by the names their parameters give them.
#[test]
fn teams_keep_the_scoreboards_order_and_names() {
    use crate::entity::Teams;
    use ruthenium_protocol::packets::play::TeamParameters;
    let parameters = |name: &str| TeamParameters {
        display_name: Tag::String(name.into()),
        prefix: Tag::String(String::new()),
        suffix: Tag::String(String::new()),
        name_tag_visibility: 0,
        collision_rule: 0,
        color: Some(12),
        options: 0,
    };
    let (mut teams, mut order) = (Teams::default(), TeamOrder::default());
    let names = ["red", "blue", "green", "Zebra", "q", "aa", "BB"];
    for name in names {
        teams.apply(
            name,
            0,
            Some(&parameters(&name.to_uppercase())),
            &[format!("{name}1")],
        );
        order.put(name);
    }
    for name in ["blue", "q"] {
        teams.apply(name, 1, None, &[]);
        order.remove(name);
    }
    let shown: Vec<&str> = teams.spectator_ordered().map(|t| t.name.as_str()).collect();
    assert_eq!(shown, order.iter().collect::<Vec<_>>());
    assert_eq!(shown.len(), 5);
    let red = teams.spectator_ordered().find(|t| t.name == "red").unwrap();
    assert_eq!(red.display_name, Tag::String("RED".into()));
    assert_eq!(teams.spectator_members("red").collect::<Vec<_>>(), ["red1"]);
    // Added without parameters: called by its name.
    teams.apply("plain", 0, None, &[]);
    let plain = teams
        .spectator_ordered()
        .find(|t| t.name == "plain")
        .unwrap();
    assert_eq!(plain.display_name, Tag::String("plain".into()));
}
