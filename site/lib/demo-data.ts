import zlib from "node:zlib";
import { crc32, gameIdFromTitle, sha256Hex, validatePaths } from "./pack-validator";
import type {
  PackCharacterEntry,
  PackManifest,
  VersionEntry,
  WebPackItem,
} from "./types";

export interface ZipInputFile {
  name: string;
  data: Buffer;
  compress?: boolean;
}

/**
 * Pure-Node deterministic ZIP archive writer (store or raw deflate).
 * Produces standard ZIP files that pass both Node validatePackZip() and Rust pack-format.
 */
export function buildZipArchive(files: ZipInputFile[]): Buffer {
  const localParts: Buffer[] = [];
  const centralParts: Buffer[] = [];
  let offset = 0;

  for (const file of files) {
    const nameBytes = Buffer.from(file.name, "utf8");
    const uncompressed = file.data;
    const entryCrc = crc32(uncompressed);
    const shouldCompress = file.compress !== false && uncompressed.length > 64;
    const deflated = shouldCompress ? zlib.deflateRawSync(uncompressed) : uncompressed;
    const useDeflate = shouldCompress && deflated.length < uncompressed.length;
    const payload = useDeflate ? deflated : uncompressed;
    const method = useDeflate ? 8 : 0;

    // Local file header (30 bytes + name)
    const localHeader = Buffer.alloc(30);
    localHeader.writeUInt32LE(0x04034b50, 0); // signature
    localHeader.writeUInt16LE(20, 4); // version needed to extract (2.0)
    localHeader.writeUInt16LE(0x0800, 6); // general purpose bit flag (UTF-8)
    localHeader.writeUInt16LE(method, 8);
    localHeader.writeUInt16LE(0, 10); // mod time
    localHeader.writeUInt16LE(0x5421, 12); // mod date (deterministic)
    localHeader.writeUInt32LE(entryCrc, 14);
    localHeader.writeUInt32LE(payload.length, 18);
    localHeader.writeUInt32LE(uncompressed.length, 22);
    localHeader.writeUInt16LE(nameBytes.length, 26);
    localHeader.writeUInt16LE(0, 28); // extra field length

    localParts.push(localHeader, nameBytes, payload);

    // Central directory header (46 bytes + name)
    const centralHeader = Buffer.alloc(46);
    centralHeader.writeUInt32LE(0x02014b50, 0); // signature
    centralHeader.writeUInt16LE(20, 4); // version made by
    centralHeader.writeUInt16LE(20, 6); // version needed
    centralHeader.writeUInt16LE(0x0800, 8); // flags (UTF-8)
    centralHeader.writeUInt16LE(method, 10);
    centralHeader.writeUInt16LE(0, 12); // mod time
    centralHeader.writeUInt16LE(0x5421, 14); // mod date
    centralHeader.writeUInt32LE(entryCrc, 16);
    centralHeader.writeUInt32LE(payload.length, 20);
    centralHeader.writeUInt32LE(uncompressed.length, 24);
    centralHeader.writeUInt16LE(nameBytes.length, 28);
    centralHeader.writeUInt16LE(0, 30); // extra length
    centralHeader.writeUInt16LE(0, 32); // comment length
    centralHeader.writeUInt16LE(0, 34); // disk number start
    centralHeader.writeUInt16LE(0, 36); // internal attrs
    centralHeader.writeUInt32LE(0, 38); // external attrs
    centralHeader.writeUInt32LE(offset, 42); // relative offset of local header

    centralParts.push(centralHeader, nameBytes);

    offset += localHeader.length + nameBytes.length + payload.length;
  }

  const centralSize = centralParts.reduce((sum, buf) => sum + buf.length, 0);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0); // EOCD signature
  eocd.writeUInt16LE(0, 4); // disk number
  eocd.writeUInt16LE(0, 6); // disk with central dir
  eocd.writeUInt16LE(files.length, 8);
  eocd.writeUInt16LE(files.length, 10);
  eocd.writeUInt32LE(centralSize, 12);
  eocd.writeUInt32LE(offset, 16);
  eocd.writeUInt16LE(0, 20); // comment length

  return Buffer.concat([...localParts, ...centralParts, eocd]);
}

interface DemoPackVersionSpec {
  version: number;
  release: string;
  game_build: string | null;
  published_at: string;
  files: { path: string; content: string }[];
}

interface DemoPackSpec {
  game_title: string;
  locale: string;
  engine: string;
  dialect: string;
  description: string;
  author_name: string;
  tags: string[];
  featured: boolean;
  characters: PackCharacterEntry[];
  versions: DemoPackVersionSpec[];
}

export interface DemoPackRecord {
  item: WebPackItem;
  manifest: PackManifest;
  versions: VersionEntry[];
  archives: Map<number, { bytes: Buffer; sha256: string; filename: string }>;
}

const DEMO_SPECS: DemoPackSpec[] = [
  {
    game_title: "Hollow Knight: Silksong",
    locale: "ar",
    engine: "Unity",
    dialect: "egyptian_cairene",
    description:
      "حزمة تجريبية توضح تعريب الحوارات والمهام واليوميات بأسلوب متعدد اللهجات (مصري بسيط للقرويين، إسكندراني للبحارة، وفصحى مباشرة للمحاربين) مع إبقاء أسماء الزعماء والقوائم بالإنجليزية لسهولة البحث في الأدلة.",
    author_name: "Game Translation Lab (Demo)",
    tags: ["multi-dialect", "amiri-font", "sample"],
    featured: true,
    characters: [
      {
        name: "Hornet",
        dialect: "direct_arabic",
        group: "Heroes",
        notes: "نبرة مباشرة وقوية ومختصرة.",
        avatar_url: null,
        dialogue_samples: [
          {
            scene: "Bellhart Entrance",
            source: "Stand aside. I did not climb through silk and ruin to turn back now.",
            translated: "تنحَّ جانباً. لم أتسلّق كل هذا الحرير والخراب لأعود أدراجي الآن.",
          },
          {
            scene: "Bonebottom",
            source: "Keep your bells silent until the hunters pass.",
            translated: "أبقوا أجراسكم صامتة حتى يمرّ الصيادون.",
          },
          {
            scene: "Citadel Gate",
            source: "If this kingdom demands a reckoning, I will give it one.",
            translated: "إن كانت هذه المملكة تطالب بحساب، فسأمنحها إياه.",
          },
        ],
      },
      {
        name: "Shakra",
        dialect: "saidi",
        group: "Warriors",
        notes: "محاربة رحالة بنبرة حاسمة.",
        avatar_url: null,
        dialogue_samples: [
          {
            scene: "Moss Grotto",
            source: "Easy there, traveler. These hills don't forgive a careless blade.",
            translated: "على مهلك يا مسافر، التلال دي مابتسامحش اللي سلاحه نايم.",
          },
          {
            scene: "Hunter's March",
            source: "My maps are honest, same as my word. Stay close and you'll live.",
            translated: "خرايطي صادقة زي كلمتي، خليك قريب مني وهتعيش.",
          },
          {
            scene: "Campfire",
            source: "Rest while you can. Tomorrow the wind brings steel.",
            translated: "ارتاح طول ما فيك نفس، بكرة الريح هتجيبلنا الحديد.",
          },
        ],
      },
      {
        name: "Forge Daughter",
        dialect: "egyptian_cairene",
        group: "Artisans",
        notes: "حدادة القرية بلغة دافئة وعملية.",
        avatar_url: null,
        dialogue_samples: [
          {
            scene: "Village Forge",
            source: "Hand me that needle before it snaps in half! I can fix it good as new.",
            translated: "هاتي الإبرة دي قبل ما تتكسر نصين! هظبطهالك ترجع أحسن من الجديدة.",
          },
          {
            scene: "Deep Docks",
            source: "Need extra silk tools? Bring me fresh shell shards and we'll talk.",
            translated: "محتاجة عدة حرير زيادة؟ هاتيلي شظايا صدف طازة ونتفق.",
          },
          {
            scene: "Shop Greeting",
            source: "Welcome back, hero. Fire's hot and my hammer's ready.",
            translated: "أهلاً بيك تاني يا بطل، النار والعانة والمطرقة جاهزة.",
          },
        ],
      },
      {
        name: "Caretaker",
        dialect: "egyptian_warm",
        group: "Elders",
        notes: "راعي مسن بنبرة هادئة ودافئة.",
        avatar_url: null,
        dialogue_samples: [
          {
            scene: "Bell Sanctuary",
            source: "Sit by the lantern, child. The road grows unkind after dusk.",
            translated: "اقعدي جنب الفانوس يا بنتي، الطريق بيبقى قاسي بعد المغرب.",
          },
          {
            scene: "Old Archive",
            source: "The stones remember every song these halls once heard.",
            translated: "الحجارة دي فاكرة كل أغنية سمعتها القاعات زمان.",
          },
          {
            scene: "Farewell",
            source: "Go softly. A stubborn spirit is lighter than heavy armor.",
            translated: "روحي بالسلامة، الروح العنيدة أخف من ألف درع تقيل.",
          },
        ],
      },
    ],
    versions: [
      {
        version: 1,
        release: "0.1.0-demo",
        game_build: "1.1.33404.0",
        published_at: "2026-12-20T14:00:00Z",
        files: [
          {
            path: "Hollow Knight Silksong_Data/StreamingAssets/Arabic/Dialogues.xml",
            content:
              '<?xml version="1.0" encoding="utf-8"?>\n<entries>\n  <entry name="HORNET_GREET">الطريق أمامنا صعب، لكني مستعدة.</entry>\n  <entry name="VILLAGER_HELLO">أهلاً يا غريبة، استريحي شوية قبل ما تكملي.</entry>\n</entries>\n',
          },
          {
            path: "Hollow Knight Silksong_Data/StreamingAssets/Arabic/Quests.xml",
            content:
              '<?xml version="1.0" encoding="utf-8"?>\n<entries>\n  <entry name="QUEST_SILK_01">تتبّع خيوط الحرير إلى القلعة العلوية.</entry>\n</entries>\n',
          },
        ],
      },
      {
        version: 2,
        release: "0.2.0-demo",
        game_build: "1.1.33404.0",
        published_at: "2026-12-28T18:30:00Z",
        files: [
          {
            path: "Hollow Knight Silksong_Data/StreamingAssets/Arabic/Dialogues.xml",
            content:
              '<?xml version="1.0" encoding="utf-8"?>\n<entries>\n  <entry name="HORNET_GREET">الطريق أمامنا صعب، لكنني لا أتراجع.</entry>\n  <entry name="VILLAGER_HELLO">أهلاً يا غريبة، استريحي شوية عند النار قبل ما تكملي طريقك.</entry>\n  <entry name="CARETAKER_NOTE">المدينة القديمة لا تنسى من ساروا في أروقتها.</entry>\n</entries>\n',
          },
          {
            path: "Hollow Knight Silksong_Data/StreamingAssets/Arabic/Quests.xml",
            content:
              '<?xml version="1.0" encoding="utf-8"?>\n<entries>\n  <entry name="QUEST_SILK_01">تتبّع خيوط الحرير نحو القلعة العلوية.</entry>\n  <entry name="QUEST_BELL_02">استعد جرس الحراسة من المنحدرات الشرقية.</entry>\n</entries>\n',
          },
          {
            path: "Hollow Knight Silksong_Data/StreamingAssets/Arabic/Journal.xml",
            content:
              '<?xml version="1.0" encoding="utf-8"?>\n<entries>\n  <entry name="JOURNAL_BELLBEAST">مخلوق مدرّع يحرس الأجراس المغمورة.</entry>\n</entries>\n',
          },
        ],
      },
    ],
  },
  {
    game_title: "It Takes Two",
    locale: "ar",
    engine: "Unreal",
    dialect: "modern_standard",
    description:
      "حزمة تجريبية لمحرك Unreal توضح بنية التعريب غير التدميري عبر ملفات .locres داخل مجلد ~mods مع دعم خط Amiri العربي.",
    author_name: "Game Translation Lab (Demo)",
    tags: ["unreal", "locres", "non-destructive", "sample"],
    featured: true,
    characters: [
      {
        name: "Cody",
        dialect: "egyptian_cairene",
        group: "Protagonists",
        notes: "عفوي ومرح ويميل للدعابة.",
        avatar_url: null,
        dialogue_samples: [
          {
            scene: "The Shed",
            source: "Wait—did we just shrink to the size of a nail?",
            translated: "استني ثانية… هو إحنا بجد صِغرنا بقينا قد المسمار؟",
          },
          {
            scene: "Treehouse",
            source: "Okay, I'll shoot the sap and you light it up. What could go wrong?",
            translated: "طيب، أنا هضرب الصمغ وإنتِ ولّعي فيه. إيه اللي ممكن يحصل غلط يعني؟",
          },
          {
            scene: "Vacuum Boss",
            source: "I knew we should have fixed that vacuum months ago!",
            translated: "كنت عارف إننا كان لازم نصلّح المكنسة دي من شهور!",
          },
        ],
      },
      {
        name: "May",
        dialect: "modern_standard",
        group: "Protagonists",
        notes: "عملية ومباشرة وحاسمة.",
        avatar_url: null,
        dialogue_samples: [
          {
            scene: "The Shed",
            source: "Stop panicking and look for a way back to the house.",
            translated: "توقّف عن الذعر ولنبحث عن طريق يعيدنا إلى المنزل.",
          },
          {
            scene: "Cuckoo Clock",
            source: "Time your jump carefully. On three—one, two, three!",
            translated: "اضبط توقيت قفزتك بدقة. عند الثلاثة: واحد، اثنان، ثلاثة!",
          },
          {
            scene: "Rose's Room",
            source: "If we want to reach Rose, we have to cooperate for once.",
            translated: "إذا أردنا الوصول إلى روز، علينا أن نتعاون ولو لمرة واحدة.",
          },
        ],
      },
      {
        name: "Dr. Hakim",
        dialect: "levantine",
        group: "Guides",
        notes: "شخصية استعراضية مرحة ومبالغة.",
        avatar_url: null,
        dialogue_samples: [
          {
            scene: "Book of Love Intro",
            source: "Welcome, my friends! I am Dr. Hakim, master of cooperation!",
            translated: "يا أهلاً وسهلاً فيكن! أنا الدكتور حكيم، أستاذ التعاون والحب!",
          },
          {
            scene: "Therapy Lesson",
            source: "Ooh, feel that tension? That means the lesson is working!",
            translated: "يا عيني، حاسين بهالتوتر؟ هيدا معناه إن الدرس عم يشتغل صح!",
          },
          {
            scene: "Bridge Trial",
            source: "Love is not a solo dance—move together or fall together!",
            translated: "الحب مو رقصة لحالك، تحركوا سوا أو بتوقعوا سوا!",
          },
        ],
      },
    ],
    versions: [
      {
        version: 1,
        release: "0.1.0-demo",
        game_build: "EA-App / Steam",
        published_at: "2026-12-26T11:15:00Z",
        files: [
          {
            path: "Nuts/Content/Localization/Game/ar/Nuts.json",
            content: JSON.stringify(
              {
                namespace: "Nuts",
                entries: {
                  INTRO_HAKIM: "أهلاً بكما! أنا الدكتور حكيم، وكتاب الحب هذا هو فرصتكما الأخيرة.",
                  COOP_HINT: "يجب أن تعملا معاً لفتح الباب التالي.",
                },
              },
              null,
              2,
            ),
          },
          {
            path: "Nuts/Content/Paks/~mods/README.txt",
            content:
              "Demo placeholder representing non-destructive Unreal ~mods/ArabicLocalization_P.pak structure.\n",
          },
        ],
      },
    ],
  },
  {
    game_title: "Minecraft for Windows",
    locale: "ar-EG",
    engine: "Text / Custom",
    dialect: "egyptian_cairene",
    description:
      "حزمة تجريبية لملفات النصوص الحرة (.lang و .json) توضح إضافة لغة عربية جديدة بجانب الإنجليزية دون تعديل الملفات الأصلية.",
    author_name: "Game Translation Lab (Demo)",
    tags: ["loose-text", "lang", "egyptian", "sample"],
    featured: true,
    characters: [
      {
        name: "System UI",
        dialect: "modern_standard",
        group: "UI",
        notes: "عربية واضحة وبسيطة للعناصر والأزرار.",
        avatar_url: null,
        dialogue_samples: [
          {
            scene: "Main Menu",
            source: "Play · Settings · Marketplace",
            translated: "العب · الإعدادات · السوق",
          },
          {
            scene: "Crafting Table",
            source: "Craft a Diamond Pickaxe to mine Obsidian.",
            translated: "اصنع فأس ألماس لتعدين حجر الأوبسيديان.",
          },
          {
            scene: "Night Warning",
            source: "You may not rest now; there are monsters nearby.",
            translated: "لا يمكنك النوم الآن؛ هناك وحوش بالقرب منك.",
          },
        ],
      },
    ],
    versions: [
      {
        version: 1,
        release: "0.1.0-demo",
        game_build: "1.26.7101.0",
        published_at: "2026-12-27T09:40:00Z",
        files: [
          {
            path: "resource_packs/vanilla/texts/ar_EG.lang",
            content: [
              "menu.play=العب",
              "menu.settings=الإعدادات",
              "item.diamond_pickaxe.name=فأس ألماس",
              "tile.crafting_table.name=طاولة التصنيع",
            ].join("\n"),
          },
          {
            path: "resource_packs/vanilla/texts/languages.json",
            content: JSON.stringify(["en_US", "en_GB", "ar_EG"], null, 2),
          },
        ],
      },
    ],
  },
  {
    game_title: "Hades",
    locale: "ar",
    engine: "Godot",
    dialect: "classical_dramatic",
    description:
      "حزمة تجريبية تعرض أسلوب الفصحى الدرامية للآلهة والشخصيات الأسطورية في ملفات ترجمة .po قياسية.",
    author_name: "Game Translation Lab (Demo)",
    tags: ["classical-arabic", "po", "mythology", "sample"],
    featured: false,
    characters: [
      {
        name: "Zagreus",
        dialect: "direct_arabic",
        group: "House of Hades",
        notes: "ساخر وواثق ومباشر.",
        avatar_url: null,
        dialogue_samples: [
          {
            scene: "Courtyard",
            source: "Right then. Another run to the surface—wish me luck, Skelly.",
            translated: "حسناً إذاً. محاولة أخرى للوصول إلى السطح — تمنَّ لي الحظ يا سكيلي.",
          },
          {
            scene: "Tartarus",
            source: "My father insists I stay put. I've never been good at listening.",
            translated: "والدي يصرّ على بقائي هنا، ولم أكن يوماً بارعاً في الطاعة.",
          },
          {
            scene: "Boon Chamber",
            source: "Olympus really knows how to make an entrance.",
            translated: "أولمبوس يجيد لفت الأنظار حقاً.",
          },
        ],
      },
      {
        name: "Hades",
        dialect: "classical_dramatic",
        group: "Olympians & Underworld",
        notes: "فصحى درامية مهيبة.",
        avatar_url: null,
        dialogue_samples: [
          {
            scene: "Great Hall",
            source: "You are a fool to think the gates of my realm will yield to you.",
            translated: "أحمقٌ أنت إن ظننتَ أن بوابات مملكتي ستخضع لعنادك.",
          },
          {
            scene: "Snowy Threshold",
            source: "There is no escape from this house, boy. Turn back at once.",
            translated: "لا مفرّ لك من هذا القصر يا فتى. عُد أدراجك في الحال.",
          },
          {
            scene: "Desk Ledger",
            source: "These ledgers will not balance themselves while you play the rebel.",
            translated: "لن تتوازن هذه السجلات من تلقاء نفسها بينما تمارس دور المتمرّد.",
          },
        ],
      },
      {
        name: "Nyx",
        dialect: "refined_arabic",
        group: "House of Hades",
        notes: "راقية وهادئة وعميقة.",
        avatar_url: null,
        dialogue_samples: [
          {
            scene: "West Hall",
            source: "The night welcomes your return, my child, quiet and unbroken.",
            translated: "الليل يرحّب بعودتك يا بنيّ، هادئاً لا يتصدّع.",
          },
          {
            scene: "Mirror of Night",
            source: "Look within the darkness, and it shall lend you its strength.",
            translated: "تأمّل في أعماق الظلام، وسيمنحك من قوته وسكينته.",
          },
          {
            scene: "Quiet Counsel",
            source: "Patience cuts deeper than anger ever could.",
            translated: "الصبرُ أبلغ أثراً من غضبٍ عابر.",
          },
        ],
      },
    ],
    versions: [
      {
        version: 1,
        release: "0.1.0-demo",
        game_build: "1.38290",
        published_at: "2026-12-24T16:20:00Z",
        files: [
          {
            path: "localization/ar/hades_dialogue.po",
            content: [
              'msgid ""',
              'msgstr ""',
              '"Language: ar\\n"',
              '"Content-Type: text/plain; charset=UTF-8\\n"',
              "",
              'msgid "ZAGREUS_001"',
              'msgstr "سأحاول الخروج مرة أخرى، مهما كلف الأمر."',
              "",
              'msgid "HADES_001"',
              'msgstr "لا مفر لك من هذا القصر يا فتى."',
            ].join("\n"),
          },
        ],
      },
    ],
  },
  {
    game_title: "Stardew Valley",
    locale: "ar",
    engine: "RPG Maker",
    dialect: "levantine",
    description:
      "حزمة تجريبية للحوارات اليومية في أجواء المزرعة الهادئة بلهجة شامية مرحة وعناصر واجهة عربية واضحة.",
    author_name: "Game Translation Lab (Demo)",
    tags: ["cozy", "levantine", "json", "sample"],
    featured: false,
    characters: [
      {
        name: "Robin",
        dialect: "levantine",
        group: "Pelican Town",
        notes: "ودودة وعملية ونشيطة.",
        avatar_url: null,
        dialogue_samples: [
          {
            scene: "Farm Arrival",
            source: "Welcome to Pelican Town! The cottage is cozy, just needs a little love.",
            translated: "يا أهلاً وسهلاً ببليكان تاون! الكوخ دافي وحلو، بس بدو شوية عناية.",
          },
          {
            scene: "Carpenter Shop",
            source: "Bring me wood and stone and I'll build you a coop in three days flat.",
            translated: "جيبلي خشب وحجر وبعملّك حظيرة خلال تلات أيام بس.",
          },
          {
            scene: "Sunny Morning",
            source: "I love the smell of fresh sawdust in the morning!",
            translated: "قديش بحب ريحة نشارة الخشب الطازة الصبح!",
          },
        ],
      },
      {
        name: "Lewis",
        dialect: "refined_arabic",
        group: "Pelican Town",
        notes: "عمدة القرية بأسلوب مهذب ورسمي.",
        avatar_url: null,
        dialogue_samples: [
          {
            scene: "Farm Arrival",
            source: "Good morning! It is an honor to welcome you to your grandfather's land.",
            translated: "صباح الخير! يسرّني أن أرحّب بك في أرض جدّك بكل ود.",
          },
          {
            scene: "Shipping Bin",
            source: "Place anything you wish to sell in this box; I'll collect it overnight.",
            translated: "ضع ما ترغب في بيعه داخل هذا الصندوق، وسأقوم بتحصيله ليلاً.",
          },
          {
            scene: "Town Festival",
            source: "Our annual harvest festival brings the entire valley together.",
            translated: "يجمع مهرجان الحصاد السنوي جميع أهالي الوادي في بهجة واحدة.",
          },
        ],
      },
    ],
    versions: [
      {
        version: 1,
        release: "0.1.0-demo",
        game_build: "1.6.15",
        published_at: "2026-12-22T12:00:00Z",
        files: [
          {
            path: "data/Dialogue.json",
            content: JSON.stringify(
              {
                Robin_Welcome: "يا أهلاً وسهلاً! كيف شايف المزرعة؟ بدها شوية شغل بس رح تطلع بتجنن.",
                Lewis_Greeting: "صباح الخير! يسعدني أن أرحب بك في بلدتنا الهادئة.",
              },
              null,
              2,
            ),
          },
        ],
      },
    ],
  },
];

function buildDemoRecord(spec: DemoPackSpec): DemoPackRecord {
  const gameId = gameIdFromTitle(spec.game_title);
  const packId = `${gameId}--${spec.locale}`;
  const title = `${spec.game_title} (${spec.locale})`;

  const archives = new Map<number, { bytes: Buffer; sha256: string; filename: string }>();
  const versions: VersionEntry[] = [];
  let latestManifest: PackManifest | null = null;

  for (const ver of spec.versions) {
    const fileEntries = ver.files.map((f) => {
      const data = Buffer.from(f.content, "utf8");
      return {
        path: f.path,
        data,
        meta: {
          path: f.path,
          sha256: sha256Hex(data),
          size: data.length,
        },
      };
    });

    const manifest: PackManifest = {
      schema_version: 1,
      game_id: gameId,
      game_title: spec.game_title,
      locale: spec.locale,
      release: ver.release,
      game_build: ver.game_build,
      dialect: spec.dialect,
      archive_sha256: "",
      characters: spec.characters,
      files: fileEntries.map((f) => f.meta),
    };

    validatePaths(manifest.files);

    const manifestBytes = Buffer.from(JSON.stringify(manifest, null, 2), "utf8");
    const zipBytes = buildZipArchive([
      { name: "manifest.json", data: manifestBytes },
      ...fileEntries.map((f) => ({ name: f.path, data: f.data })),
    ]);
    const zipSha256 = sha256Hex(zipBytes);
    const filename = `${packId}-v${ver.version}.zip`;

    archives.set(ver.version, { bytes: zipBytes, sha256: zipSha256, filename });
    versions.push({
      version: ver.version,
      release: ver.release,
      game_build: ver.game_build,
      sha256: zipSha256,
      archive_bytes: zipBytes.length,
      file_count: manifest.files.length,
      download_count: 0,
      published_at: ver.published_at,
      download_url: `/v1/packs/${encodeURIComponent(packId)}/versions/${ver.version}/archive`,
    });
    latestManifest = manifest;
  }

  versions.sort((a, b) => b.version - a.version);
  const latest = versions[0];
  const manifest = latestManifest!;

  const item: WebPackItem = {
    pack_id: packId,
    game_id: gameId,
    game_title: spec.game_title,
    locale: spec.locale,
    title,
    latest_version: latest.version,
    sha256: latest.sha256,
    archive_bytes: latest.archive_bytes,
    engine: spec.engine,
    dialect: spec.dialect,
    description: spec.description,
    author_name: spec.author_name,
    tags: spec.tags,
    featured: spec.featured,
    download_count: 0,
    release: latest.release,
    game_build: latest.game_build,
    file_count: manifest.files.length,
    patch_count: manifest.files.filter((f) => Boolean(f.patch)).length,
    character_count: manifest.characters?.length ?? 0,
    version_count: versions.length,
    published_at: latest.published_at,
    updated_at: latest.published_at,
  };

  return { item, manifest, versions, archives };
}

interface GlobalWithDemoStore {
  __gtlDemoPacks?: DemoPackRecord[];
}

const g = globalThis as typeof globalThis & GlobalWithDemoStore;

export function getDemoPacks(): DemoPackRecord[] {
  if (!g.__gtlDemoPacks) {
    g.__gtlDemoPacks = DEMO_SPECS.map(buildDemoRecord);
  }
  return g.__gtlDemoPacks;
}

export function incrementDemoDownload(packId: string, version: number): void {
  const record = getDemoPacks().find((p) => p.item.pack_id === packId);
  if (!record) return;
  const ver = record.versions.find((v) => v.version === version);
  if (!ver) return;
  ver.download_count += 1;
  record.item.download_count += 1;
}
