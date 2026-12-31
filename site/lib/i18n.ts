export type Lang = "ar" | "en";
export type Theme = "dark" | "light";

export const REPO_URL = "https://github.com/HossamAbdelraof/game-localization-studio";
export const RELEASES_URL = `${REPO_URL}/releases/latest`;
export const LICENSE_URL = `${REPO_URL}/blob/main/LICENSE`;
export const MAX_ARCHIVE_BYTES = 4_400_000;

export interface DialectInfo {
  id: string;
  locale: string;
  tone: number;
  ar: string;
  en: string;
  rolesAr: string;
  rolesEn: string;
  sampleAr: string;
}

export const DIALECTS: DialectInfo[] = [
  {
    id: "modern_standard",
    locale: "ar",
    tone: 7,
    ar: "عربية واضحة بسيطة",
    en: "Clear Modern Arabic",
    rolesAr: "الواجهات، المتاجر، العناصر، المهام، السجل",
    rolesEn: "UI, shops, items, quests, journal",
    sampleAr: "اضغط للمتابعة واستكشف المنطقة التالية.",
  },
  {
    id: "direct_arabic",
    locale: "ar",
    tone: 6,
    ar: "عربية مباشرة قوية",
    en: "Direct Strong Arabic",
    rolesAr: "الأبطال، المحاربون، الفرسان",
    rolesEn: "Heroes, warriors, knights",
    sampleAr: "لا تراجع الآن. الطريق أمامنا مفتوح.",
  },
  {
    id: "refined_arabic",
    locale: "ar",
    tone: 5,
    ar: "عربية راقية سلسة",
    en: "Refined Fluent Arabic",
    rolesAr: "النبلاء، الدبلوماسيون، خَدَم القلاع",
    rolesEn: "Nobles, diplomats, castle servants",
    sampleAr: "يشرفني لقاؤك في هذه القاعة العريقة.",
  },
  {
    id: "classical_dramatic",
    locale: "ar",
    tone: 8,
    ar: "فصحى درامية",
    en: "Dramatic Classical",
    rolesAr: "الملوك، السحرة، الأساطير، الزعماء",
    rolesEn: "Kings, mages, legends, bosses",
    sampleAr: "لقد أيقظتَ عهداً ظنّ العالمُ أنه اندثر.",
  },
  {
    id: "egyptian_cairene",
    locale: "ar-EG",
    tone: 0,
    ar: "مصري بسيط",
    en: "Simple Egyptian",
    rolesAr: "القرويون، الحدادون، البائعون، السُعاة",
    rolesEn: "Villagers, smiths, vendors, couriers",
    sampleAr: "أهلاً بيك يا بطل، محتاج سلاح جديد؟",
  },
  {
    id: "egyptian_warm",
    locale: "ar-EG",
    tone: 4,
    ar: "شعبي دافئ (كبار السن)",
    en: "Warm Elder Egyptian",
    rolesAr: "الشيوخ، الحُكماء، المعالجون، الرحالة",
    rolesEn: "Elders, pilgrims, healers",
    sampleAr: "يا ابني استنى شوية، الطريق بالليل صعب.",
  },
  {
    id: "egyptian_street",
    locale: "ar-EG",
    tone: 1,
    ar: "مصري شعبي",
    en: "Colloquial Egyptian",
    rolesAr: "اللصوص، المهرّبون، روّاد الحانات",
    rolesEn: "Rogues, smugglers, tavern folk",
    sampleAr: "وطّي صوتك شوية، الحراس في كل حتة!",
  },
  {
    id: "alexandrian",
    locale: "ar-EG",
    tone: 2,
    ar: "إسكندراني / بحراوي",
    en: "Alexandrian / Coastal",
    rolesAr: "القراصنة، البحارة، الصيادون، أهل السواحل",
    rolesEn: "Pirates, sailors, fishers, coastal folk",
    sampleAr: "الريح دي عفية يا قبطان، يلا نرفع الشراع!",
  },
  {
    id: "saidi",
    locale: "ar-EG",
    tone: 3,
    ar: "صعيدي",
    en: "Upper Egyptian (Saidi)",
    rolesAr: "الحراس، المحاربون، أهل الجبل والجنوب",
    rolesEn: "Warriors, guards, mountain/southern folk",
    sampleAr: "الدار دي أمان يا ضيف، ماحدش هيقربلك.",
  },
  {
    id: "levantine",
    locale: "ar-LB",
    tone: 5,
    ar: "شامي مرح",
    en: "Playful Levantine",
    rolesAr: "القوافل، السيرك، المسافرون، العلماء الغريبون",
    rolesEn: "Caravans, circus, travelers, eccentric scholars",
    sampleAr: "يا أهلا وسهلا! شوف شو جبنالك اليوم.",
  },
  {
    id: "gulf",
    locale: "ar-SA",
    tone: 0,
    ar: "خليجي",
    en: "Gulf Arabic",
    rolesAr: "التجار، مسافرو الواحات والصحراء",
    rolesEn: "Merchants, oasis & desert travelers",
    sampleAr: "حياك الله، الزاد والماء جاهزين للسفر.",
  },
  {
    id: "maghrebi_light",
    locale: "ar-MA",
    tone: 9,
    ar: "مغاربي مخفف",
    en: "Light Maghrebi",
    rolesAr: "البحارة والغرباء من البلاد البعيدة",
    rolesEn: "Sailors & travelers from distant lands",
    sampleAr: "مرحبا خويا، هاد الطريق يوصل للميناء.",
  },
];

const DIALECT_MAP = new Map<string, DialectInfo>(DIALECTS.map((d) => [d.id, d]));

export function getDialectInfo(id: string | null | undefined): DialectInfo | null {
  if (!id) return null;
  const key = id.trim().toLowerCase();
  return DIALECT_MAP.get(key) ?? null;
}

export function getDialectLabel(id: string | null | undefined, lang: Lang): string {
  if (!id) return lang === "ar" ? "متعدد اللهجات" : "Multi-dialect";
  const found = getDialectInfo(id);
  if (found) return lang === "ar" ? found.ar : found.en;
  return id.replace(/[_-]+/g, " ");
}

export function getDialectTone(id: string | null | undefined): number {
  const found = getDialectInfo(id);
  if (found) return found.tone;
  if (!id) return 9;
  let hash = 0;
  for (let i = 0; i < id.length; i += 1) {
    hash = (hash * 31 + id.charCodeAt(i)) >>> 0;
  }
  return hash % 10;
}

export function getEngineTone(engine: string | null | undefined): number {
  const key = (engine ?? "").toLowerCase();
  if (key.includes("unreal")) return 5;
  if (key.includes("unity")) return 2;
  if (key.includes("godot")) return 7;
  if (key.includes("ren")) return 1;
  if (key.includes("rpg")) return 0;
  if (key.includes("loose") || key.includes("text")) return 4;
  return 9;
}

export interface EngineCardInfo {
  id: string;
  name: string;
  tone: number;
  formats: string;
  ar: string;
  en: string;
  noteAr: string;
  noteEn: string;
}

export const ENGINES: EngineCardInfo[] = [
  {
    id: "unreal",
    name: "Unreal Engine",
    tone: 5,
    formats: ".locres · .pak (v3–v11)",
    ar: "استخراج وترجمة ملفات .locres داخل أرشيفات .pak غير المشفّرة مع استبدال الخط بـ Amiri.",
    en: "Extracts and translates .locres inside unencrypted .pak (v3–v11) with Amiri font support.",
    noteAr: "يُثبّت كملف باتش منفصل ~mods دون المساس بالملف الأصلي.",
    noteEn: "Installs cleanly via ~mods override without touching originals.",
  },
  {
    id: "unity",
    name: "Unity",
    tone: 2,
    formats: ".assets · LZ4 bundles · StreamingAssets",
    ar: "دعم TextAsset وحزم LZ4 وStreamingAssets، مع ملف تعريف مخصّص لـ Hollow Knight: Silksong.",
    en: "Supports TextAsset, LZ4 bundles, and StreamingAssets, plus a dedicated Silksong AES-256 XML profile.",
    noteAr: "يحافظ على اللغة الإنجليزية الأصلية مع خيار اللغة العربية.",
    noteEn: "Preserves original English alongside Arabic language option.",
  },
  {
    id: "godot",
    name: "Godot",
    tone: 7,
    formats: ".po · .pck · external text",
    ar: "التعامل مع ملفات النصوص الخارجية أو ملفات الترجمة .po داخل حزم .pck.",
    en: "Handles external text files and .po localization catalogs inside .pck archives.",
    noteAr: "مناسب لألعاب الأندي المبنية على Godot 3/4.",
    noteEn: "Ideal for indie titles built on Godot 3 and 4.",
  },
  {
    id: "renpy",
    name: "Ren'Py",
    tone: 1,
    formats: "game/tl/<locale>/*.rpy",
    ar: "إضافة العربية كلغة مستقلة جديدة داخل game/tl مع تحذير أمان واضح قبل التثبيت.",
    en: "Adds Arabic as a dedicated new language inside game/tl with safety checks in the installer.",
    noteAr: "يتحقق المثبّت من أي ملفات سكربت .rpy قبل التطبيق.",
    noteEn: "Installer warns explicitly before installing executable .rpy scripts.",
  },
  {
    id: "rpgmaker",
    name: "RPG Maker MV / MZ",
    tone: 0,
    formats: "data/*.json · font",
    ar: "ترجمة ملفات البيانات data/*.json مباشرةً مع دعم خطوط عربية واضحة.",
    en: "Translates data/*.json files directly with clean Arabic font replacement.",
    noteAr: "يحافظ على أكواد التحكم والألوان والمتغيرات تلقائياً.",
    noteEn: "Automatically protects control codes, colors, and variables.",
  },
  {
    id: "loose",
    name: "Loose Text Files",
    tone: 4,
    formats: "JSON · CSV · XML · PO · INI · LANG",
    ar: "وضع الملف الواحد أو مجلدات النصوص الحرة، بما فيها جداول اللغات المتعددة.",
    en: "Single-file and loose-folder localization, including multi-language lookup tables.",
    noteAr: "ممتاز للألعاب الحديثة مثل Minecraft for Windows.",
    noteEn: "Great for modern titles like Minecraft for Windows.",
  },
];

export function formatBytes(bytes: number, lang: Lang): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "—";
  if (bytes < 1024) {
    return `${bytes} ${lang === "ar" ? "بايت" : "B"}`;
  }
  const unitsEn = ["KB", "MB", "GB"];
  const unitsAr = ["ك.ب", "م.ب", "ج.ب"];
  let value = bytes / 1024;
  let idx = 0;
  while (value >= 1024 && idx < unitsEn.length - 1) {
    value /= 1024;
    idx += 1;
  }
  const formatted = value >= 100 ? value.toFixed(0) : value >= 10 ? value.toFixed(1) : value.toFixed(2);
  return `${formatted} ${lang === "ar" ? unitsAr[idx] : unitsEn[idx]}`;
}

export function formatNumber(value: number, lang: Lang): string {
  if (!Number.isFinite(value)) return "0";
  return new Intl.NumberFormat(lang === "ar" ? "en-US" : "en-US").format(value);
}

export function formatDate(iso: string | null | undefined, lang: Lang): string {
  if (!iso) return "—";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "—";
  return new Intl.DateTimeFormat(lang === "ar" ? "ar-EG" : "en-US", {
    year: "numeric",
    month: "short",
    day: "numeric",
  }).format(date);
}

export interface Dictionary {
  brandName: string;
  brandSub: string;
  nav: {
    home: string;
    library: string;
    downloads: string;
    publish: string;
    github: string;
    langSwitch: string;
    langSwitchTitle: string;
    themeLight: string;
    themeDark: string;
    menu: string;
  };
  hero: {
    eyebrow: string;
    titleStart: string;
    titleAccent: string;
    titleEnd: string;
    subtitle: string;
    ctaDownload: string;
    ctaLibrary: string;
    badgeZeroMod: string;
    badgeZeroFps: string;
    badgeBinaryDiff: string;
    statPacks: string;
    statGames: string;
    statDownloads: string;
    statEngines: string;
    demoNote: string;
    compareTitle: string;
    compareSubtitle: string;
    compareNativeLabel: string;
    compareNativeBadge: string;
    compareNativeItems: string[];
    compareModLabel: string;
    compareModBadge: string;
    compareModItems: string[];
  };
  downloads: {
    eyebrow: string;
    title: string;
    subtitle: string;
    version: string;
    size: string;
    downloads: string;
    published: string;
    checksum: string;
    copy: string;
    copied: string;
    releaseNotes: string;
    checksumFile: string;
    fallbackNote: string;
    studio: {
      name: string;
      role: string;
      file: string;
      cta: string;
      highlights: string[];
    };
    installer: {
      name: string;
      role: string;
      file: string;
      cta: string;
      highlights: string[];
    };
    requirementsTitle: string;
    requirementsText: string;
    smartScreenTitle: string;
    smartScreenText: string;
  };
  featured: {
    eyebrow: string;
    title: string;
    subtitle: string;
    viewAll: string;
    empty: string;
  };
  workflow: {
    eyebrow: string;
    title: string;
    subtitle: string;
    steps: { num: string; title: string; desc: string; detail: string }[];
  };
  dialectsSection: {
    eyebrow: string;
    title: string;
    subtitle: string;
    rolesLabel: string;
  };
  enginesSection: {
    eyebrow: string;
    title: string;
    subtitle: string;
    unsupportedTitle: string;
    unsupportedItems: string[];
  };
  trust: {
    title: string;
    items: { title: string; desc: string }[];
  };
  pack: {
    version: string;
    files: string;
    patches: string;
    characters: string;
    downloads: string;
    size: string;
    author: string;
    build: string;
    updated: string;
    downloadZip: string;
    details: string;
    demoBadge: string;
    featuredBadge: string;
    multiDialect: string;
    unknownEngine: string;
  };
  library: {
    eyebrow: string;
    title: string;
    subtitle: string;
    searchPlaceholder: string;
    allEngines: string;
    allLocales: string;
    allDialects: string;
    sortUpdated: string;
    sortDownloads: string;
    sortNewest: string;
    sortTitle: string;
    clearFilters: string;
    resultsCount: string;
    loading: string;
    emptyTitle: string;
    emptySubtitle: string;
    errorText: string;
    prev: string;
    next: string;
    pageOf: string;
    demoBannerTitle: string;
    demoBannerText: string;
    publishCta: string;
  };
  detail: {
    backToLibrary: string;
    downloadLatest: string;
    installGuideTitle: string;
    installSteps: string[];
    checksumTitle: string;
    metadataTitle: string;
    gameId: string;
    packId: string;
    engine: string;
    locale: string;
    dialect: string;
    release: string;
    gameBuild: string;
    author: string;
    tags: string;
    charactersTitle: string;
    charactersEmpty: string;
    characterName: string;
    characterRole: string;
    characterDialect: string;
    filesTitle: string;
    filesPath: string;
    filesType: string;
    filesSize: string;
    filesHash: string;
    typePatch: string;
    typeNew: string;
    versionsTitle: string;
    versionsVersion: string;
    versionsRelease: string;
    versionsBuild: string;
    versionsSize: string;
    versionsDownloads: string;
    versionsDate: string;
    versionsAction: string;
    download: string;
  };
  publish: {
    eyebrow: string;
    title: string;
    subtitle: string;
    demoWarningTitle: string;
    demoWarningText: string;
    disabledTitle: string;
    disabledText: string;
    formTitle: string;
    formSubtitle: string;
    dropTitle: string;
    dropHint: string;
    selectedFile: string;
    removeFile: string;
    tokenLabel: string;
    tokenPlaceholder: string;
    tokenHint: string;
    engineLabel: string;
    enginePlaceholder: string;
    authorLabel: string;
    authorPlaceholder: string;
    descLabel: string;
    descPlaceholder: string;
    tagsLabel: string;
    tagsPlaceholder: string;
    submit: string;
    submitting: string;
    fileRequired: string;
    fileTooLarge: string;
    fileTypeInvalid: string;
    tokenRequired: string;
    successTitle: string;
    successText: string;
    openPack: string;
    uploadAnother: string;
    genericError: string;
    studioTitle: string;
    studioSubtitle: string;
    catalogUrlLabel: string;
    endpointsLabel: string;
    studioSteps: string[];
  };
  footer: {
    tagline: string;
    productTitle: string;
    resourcesTitle: string;
    legalNote: string;
    license: string;
    copyright: string;
  };
}

export const DICTIONARY: Record<Lang, Dictionary> = {
  ar: {
    brandName: "استوديو ترجمة الألعاب",
    brandSub: "Game Translation Lab",
    nav: {
      home: "الرئيسية",
      library: "المكتبة",
      downloads: "التنزيلات",
      publish: "نشر حزمة",
      github: "GitHub",
      langSwitch: "EN",
      langSwitchTitle: "Switch to English (LTR)",
      themeLight: "الوضع الفاتح",
      themeDark: "الوضع الداكن",
      menu: "القائمة",
    },
    hero: {
      eyebrow: "مفتوح المصدر · بدون مودات · صفر تأثير على الأداء",
      titleStart: "ترجمة ألعابك إلى",
      titleAccent: "العربية واللهجات",
      titleEnd: "بدون التأثير على الإطارات",
      subtitle:
        "منصة متكاملة لاستخراج نصوص الألعاب، وتخصيص 12 لهجة عربية حسب الشخصية والمكان، وتثبيت الترجمات عبر باتشات ثنائية آمنة — دون أي محمّل مودات يعمل أثناء اللعب.",
      ctaDownload: "تنزيل الاستديو والمثبّت",
      ctaLibrary: "تصفّح مكتبة الترجمات",
      badgeZeroMod: "بدون BepInEx أو مودات",
      badgeZeroFps: "صفر هبوط في FPS",
      badgeBinaryDiff: "فروقات ثنائية آمنة",
      statPacks: "حزمة ترجمة",
      statGames: "لعبة مدعومة",
      statDownloads: "عملية تنزيل",
      statEngines: "محركات ألعاب",
      demoNote: "بيانات عرض تجريبية محلية (بدون قاعدة بيانات PostgreSQL متصلة)",
      compareTitle: "لماذا الترجمة الأصلية المباشرة؟",
      compareSubtitle: "مقارنة مع محمّلات المودات التقليدية أثناء اللعب",
      compareNativeLabel: "Game Translation Lab",
      compareNativeBadge: "موصى به",
      compareNativeItems: [
        "باتش مباشر على ملفات اللغة — صفر حمل إضافي في الـ CPU/RAM",
        "اللغة الإنجليزية الأصلية تبقى سليمة ويمكن الاستعادة بضغطة واحدة",
        "تحقق SHA-256 وفروقات ثنائية لا تحتوي أبداً على ملفات اللعبة الأصلية",
      ],
      compareModLabel: "المودات التقليدية",
      compareModBadge: "أعباء تشغيل",
      compareModItems: [
        "حقن مكتبات DLL ومحمّلات مودات تعمل في الخلفية طوال اللعب",
        "احتمالية تعطل اللعبة بعد كل تحديث أو هبوط في الأداء",
        "توزيع ملفات كاملة قد يعرض الحزمة لمشكلات حقوق النشر",
      ],
    },
    downloads: {
      eyebrow: "أحدث إصدار لنظام Windows",
      title: "نزّل الأدوات الرسمية مباشرةً",
      subtitle:
        "تطبيقان خفيفان ومفتوحا المصدر (MIT) مبنيان بـ Rust: الاستديو لصنّاع الترجمة، والمثبّت للاعبين لتثبيت التحديثات واستعادة الأصل بأمان.",
      version: "الإصدار",
      size: "الحجم",
      downloads: "التنزيلات",
      published: "تاريخ النشر",
      checksum: "بصمة SHA-256",
      copy: "نسخ",
      copied: "تم النسخ",
      releaseNotes: "ملاحظات الإصدار على GitHub",
      checksumFile: "ملف SHA256SUMS.txt",
      fallbackNote: "تُعرض روابط التنزيل المباشرة الاحتياطية لعدم التمكن من الوصول إلى واجهة GitHub الآن.",
      studio: {
        name: "استوديو ترجمة الألعاب",
        role: "لصنّاع المحتوى والمترجمين",
        file: "game-translation-lab.exe",
        cta: "تنزيل الاستديو",
        highlights: [
          "استخراج نصوص آمن للقراءة فقط دون تعديل مجلد اللعبة",
          "اكتشاف الشخصيات واللور + 12 لهجة عربية قابلة للتخصيص",
          "أوضاع Turbo وCloud Batch وربط الوكلاء الخارجيين (TSV)",
          "تصدير ZIP أو النشر بضغطة واحدة إلى مكتبة الترجمات",
        ],
      },
      installer: {
        name: "مثبّت لغات الألعاب",
        role: "للاعبين — تثبيت فوري وآمن",
        file: "game-language-installer.exe",
        cta: "تنزيل المثبّت",
        highlights: [
          "كشف تلقائي لألعاب Steam وXbox Game Pass وEA وGOG",
          "مطابقة إصدار اللعبة ومنع تثبيت باتش غير متوافق",
          "تثبيت معاملي (Transactional) مع نسخ احتياطية موثقة",
          "استعادة الملفات الأصلية والتحقق من التحديثات بسهولة",
        ],
      },
      requirementsTitle: "متطلبات التشغيل",
      requirementsText: "Windows 10 / 11 (64-bit) — لا يحتاج إلى تثبيت أو صلاحيات معقّدة.",
      smartScreenTitle: "تنبيه Windows SmartScreen",
      smartScreenText:
        "الملفات التنفيذية مفتوحة المصدر (MIT) وغير موقّعة رقمياً بشهادة مدفوعة حالياً. إذا ظهرت رسالة SmartScreen اضغط More info ← Run anyway. يمكنك مطابقة البصمة مع SHA256SUMS.txt.",
    },
    featured: {
      eyebrow: "مكتبة المجتمع",
      title: "أبرز الترجمات المتاحة",
      subtitle: "حزم جاهزة للتنزيل المباشر أو التثبيت التلقائي عبر مثبّت لغات الألعاب.",
      viewAll: "عرض جميع الترجمات",
      empty: "لا توجد حزم منشورة حالياً. يمكنك رفع أول حزمة من صفحة النشر.",
    },
    workflow: {
      eyebrow: "منهجية العمل",
      title: "من ملفات اللعبة إلى ترجمة بلهجات حيّة في 6 خطوات",
      subtitle: "خط أنابيب متكامل مصمم للحفاظ على روح اللعبة وسلامة ملفاتها في كل مرحلة.",
      steps: [
        {
          num: "01",
          title: "قراءة اللعبة بأمان",
          desc: "فحص واستخراج للقراءة فقط بدون لمس مجلد اللعبة الأصلي.",
          detail: "يدعم المحركات الرئيسية أو ملفات JSON/CSV/PO/XML/INI/LANG الفردية.",
        },
        {
          num: "02",
          title: "تعرّف على الشخصيات",
          desc: "جمع معلومات الشخصيات والأماكن تلقائياً من الويكي.",
          detail: "يرسل اسم اللعبة فقط لبناء قاموس سياق دقيق لكل شخصية.",
        },
        {
          num: "03",
          title: "توزيع 12 لهجة عربية",
          desc: "أولوية ذكية: الشخصية ← المجموعة ← المكان ← السطر.",
          detail: "تتحدث القوافل بالشامي، والبحارة بالإسكندراني، والملوك بالفصحى الدرامية.",
        },
        {
          num: "04",
          title: "الترجمة والمراجعة الآلية",
          desc: "ترجمة مشهد بمشهد مع فحص جودة وإعادة تصحيح حتى 3 مرات.",
          detail: "حماية تلقائية للمتغيرات وأكواد الألوان والوسوم البرمجية.",
        },
        {
          num: "05",
          title: "مزوّدو الذكاء الاصطناعي",
          desc: "يعمل محلياً أو سحابياً عبر 6 مزوّدين مختلفين.",
          detail: "LM Studio، Ollama، Gemini، NVIDIA NIM، OpenAI-Compatible، Anthropic.",
        },
        {
          num: "06",
          title: "الحزمة والنشر والتثبيت",
          desc: "فروقات ثنائية موثقة بـ SHA-256 + خط Amiri عند الحاجة.",
          detail: "تصدير ZIP أو نشر مباشر للمكتبة وتثبيت فوري عبر المثبّت.",
        },
      ],
    },
    dialectsSection: {
      eyebrow: "ثراء لغوي حقيقي",
      title: "12 لهجة عربية جاهزة وقابلة للتعديل",
      subtitle:
        "بدل ترجمة آلية مسطّحة بنبرة واحدة، يحصل كل عالم وشخصية على أسلوب كلام يعكس هويته داخل اللعبة.",
      rolesLabel: "الأدوار المقترحة",
    },
    enginesSection: {
      eyebrow: "التوافق التقني",
      title: "محركات الألعاب المدعومة",
      subtitle: "دعم عملي ومباشر للمحركات الأكثر انتشاراً في ألعاب الأندي والألعاب الكبرى.",
      unsupportedTitle: "صيغ غير مدعومة حالياً (لشفافية كاملة)",
      unsupportedItems: [
        "حزم Unreal .pak المضغوطة بخوارزمية Oodle (يتم رصدها فقط؛ الدعم حالياً لـ zlib أو غير المضغوط)",
        "نظام Unreal IoStore (.utoc / .ucas)",
        "حزم Unity Addressables المضغوطة بـ LZMA",
        "أرشيفات Ren'Py المجمّعة (.rpa / .rpyc)",
        "ملفات Godot .translation الثنائية المجمّعة",
      ],
    },
    trust: {
      title: "مصمم للأمان القانوني والتقني",
      items: [
        {
          title: "فروقات ثنائية فقط",
          desc: "لا تحتوي أي حزمة على الملفات الأصلية المحمية بحقوق النشر — فقط الفرق المرتبط ببصمة SHA-256.",
        },
        {
          title: "صفر تأثير على الأداء",
          desc: "لا توجد إضافات تعمل في الخلفية أو تحقن نفسها في الذاكرة أثناء اللعب.",
        },
        {
          title: "نسخ احتياطي واستعادة",
          desc: "المثبّت ينفذ التثبيت كمعاملة واحدة ويسمح باستعادة اللعبة لأصلها في أي لحظة.",
        },
        {
          title: "رخصة MIT مفتوحة",
          desc: "الاستديو والمثبّت والمنصة مفتوحة المصدر بالكامل وقابلة للتدقيق على GitHub.",
        },
      ],
    },
    pack: {
      version: "إصدار",
      files: "ملف",
      patches: "باتش",
      characters: "شخصية",
      downloads: "تنزيل",
      size: "الحجم",
      author: "بواسطة",
      build: "إصدار اللعبة",
      updated: "آخر تحديث",
      downloadZip: "تنزيل ZIP",
      details: "التفاصيل",
      demoBadge: "تجريبي",
      featuredBadge: "مميز",
      multiDialect: "متعدد اللهجات",
      unknownEngine: "ملفات نصية",
    },
    library: {
      eyebrow: "مكتبة الترجمات",
      title: "تصفّح حزم التعريب المتاحة",
      subtitle: "ابحث وصفِّ حسب المحرك أو اللغة أو اللهجة، وحمّل الحزمة مباشرة أو عبر مثبّت لغات الألعاب.",
      searchPlaceholder: "ابحث باسم اللعبة أو الوسوم أو اللهجة...",
      allEngines: "كل المحركات",
      allLocales: "كل اللغات",
      allDialects: "كل اللهجات",
      sortUpdated: "الأحدث تحديثاً",
      sortDownloads: "الأكثر تنزيلاً",
      sortNewest: "المضاف حديثاً",
      sortTitle: "أبجدياً (العنوان)",
      clearFilters: "مسح الفلاتر",
      resultsCount: "حزمة متاحة",
      loading: "جارٍ تحميل الحزم...",
      emptyTitle: "لا توجد نتائج مطابقة",
      emptySubtitle: "جرّب تعديل كلمات البحث أو مسح بعض الفلاتر.",
      errorText: "تعذّر تحميل بيانات المكتبة حالياً. حاول مرة أخرى.",
      prev: "السابق",
      next: "التالي",
      pageOf: "صفحة {page} من {total}",
      demoBannerTitle: "وضع العرض التجريبي (Demo Mode)",
      demoBannerText:
        "الموقع يعمل حالياً بدون متغير DATABASE_URL. الحزم المعروضة هي نماذج توضيحية بأرشيفات ZIP صالحة للاختبار المحلي.",
      publishCta: "رفع حزمة جديدة",
    },
    detail: {
      backToLibrary: "العودة إلى المكتبة",
      downloadLatest: "تنزيل أحدث إصدار (ZIP)",
      installGuideTitle: "التثبيت عبر مثبّت لغات الألعاب",
      installSteps: [
        "نزّل game-language-installer.exe من صفحة التنزيلات وشغّله على Windows.",
        "سيتعرّف المثبّت تلقائياً على ألعابك المثبتة من Steam أو Xbox Game Pass أو EA أو GOG.",
        "اختر اللعبة واضغط تثبيت — أو اختر ملف الـ ZIP الذي نزّلته يدوياً.",
        "لإزالة الترجمة في أي وقت، اضغط زر استعادة الملفات الأصلية.",
      ],
      checksumTitle: "بصمة التحقق (SHA-256)",
      metadataTitle: "تفاصيل الحزمة",
      gameId: "معرّف اللعبة",
      packId: "معرّف الحزمة",
      engine: "المحرك",
      locale: "اللغة",
      dialect: "اللهجة الأساسية",
      release: "رقم الإصدار",
      gameBuild: "بنية اللعبة المتوافقة",
      author: "الناشر",
      tags: "الوسوم",
      charactersTitle: "الشخصيات وتوزيع اللهجات",
      charactersEmpty: "لا يتضمن البيان جدول شخصيات منفصل لهذه الحزمة.",
      characterName: "الشخصية",
      characterRole: "الدور / الملاحظات",
      characterDialect: "اللهجة",
      filesTitle: "الملفات والباتشات الثنائية",
      filesPath: "المسار داخل اللعبة",
      filesType: "النوع",
      filesSize: "الحجم",
      filesHash: "بصمة SHA-256",
      typePatch: "باتش ثنائي",
      typeNew: "ملف جديد",
      versionsTitle: "سجل الإصدارات",
      versionsVersion: "الإصدار",
      versionsRelease: "التسمية",
      versionsBuild: "بنية اللعبة",
      versionsSize: "الحجم",
      versionsDownloads: "التنزيلات",
      versionsDate: "التاريخ",
      versionsAction: "تنزيل",
      download: "تنزيل",
    },
    publish: {
      eyebrow: "وحدة النشر",
      title: "نشر حزمة ترجمة جديدة",
      subtitle: "ارفع ملف ZIP معتمد مباشرةً من المتصفح أو اربط استوديو ترجمة الألعاب بهذه المنصة.",
      demoWarningTitle: "النشر معطّل مؤقتاً (وضع العرض التجريبي)",
      demoWarningText:
        "لتمكين النشر الدائم، أضف متغير DATABASE_URL (مثل Neon Postgres) ومتغير CATALOG_PUBLISH_TOKEN في إعدادات الخادم.",
      disabledTitle: "مفتاح النشر غير مضبوط",
      disabledText: "قم بتعيين CATALOG_PUBLISH_TOKEN على الخادم لتفعيل رفع الحزم عبر المتصفح أو الاستديو.",
      formTitle: "الرفع عبر المتصفح",
      formSubtitle: "الحد الأقصى لحجم الأرشيف 4.4 م.ب عبر دوال Vercel.",
      dropTitle: "اسحب ملف الـ ZIP هنا أو اضغط للاختيار",
      dropHint: "يجب أن يحتوي الأرشيف على manifest.json بصلاحية schema_version = 1",
      selectedFile: "الملف المحدد",
      removeFile: "إزالة",
      tokenLabel: "رمز النشر (Bearer Token)",
      tokenPlaceholder: "أدخل CATALOG_PUBLISH_TOKEN",
      tokenHint: "لا يتم حفظ الرمز في المتصفح أبداً ويُستخدم لهذا الطلب فقط.",
      engineLabel: "محرك اللعبة (اختياري)",
      enginePlaceholder: "مثال: Unity أو Unreal أو Godot",
      authorLabel: "اسم المترجم / الفريق (اختياري)",
      authorPlaceholder: "مثال: فريق تعريب الألعاب",
      descLabel: "وصف مختصر للحزمة (اختياري)",
      descPlaceholder: "ماذا تشمل هذه الترجمة؟ اللهجات المستخدمة، الخط، ملاحظات مهمة...",
      tagsLabel: "الوسوم (اختياري، مفصولة بفاصلة)",
      tagsPlaceholder: "rpg, story, multi-dialect",
      submit: "تحقق ونشر الحزمة",
      submitting: "جارٍ التحقق والرفع...",
      fileRequired: "يرجى اختيار ملف ZIP أولاً.",
      fileTooLarge: "حجم الملف يتجاوز الحد المسموح به (4.4 م.ب).",
      fileTypeInvalid: "الملف يجب أن يكون بامتداد .zip فقط.",
      tokenRequired: "يرجى إدخال رمز النشر للمتابعة.",
      successTitle: "تم نشر الحزمة بنجاح!",
      successText: "أصبحت الحزمة متاحة الآن في المكتبة ولدى مثبّت لغات الألعاب.",
      openPack: "عرض صفحة الحزمة",
      uploadAnother: "رفع حزمة أخرى",
      genericError: "حدث خطأ أثناء نشر الحزمة.",
      studioTitle: "النشر المباشر من الاستديو",
      studioSubtitle: "اربط Game Translation Lab وGame Language Installer بنفس عنوان هذه المنصة.",
      catalogUrlLabel: "عنوان الكتالوج (Catalog URL)",
      endpointsLabel: "نقاط النهاية المتوافقة مع سطح المكتب",
      studioSteps: [
        "افتح Game Translation Lab وانتقل إلى تبويب النشر (Publish).",
        "الصق عنوان الكتالوج أعلاه وأدخل رمز CATALOG_PUBLISH_TOKEN.",
        "اضغط نشر بعد تصدير الحزمة ليظهر تحديث جديد تلقائياً لدى اللاعبين في المثبّت.",
      ],
    },
    footer: {
      tagline: "منصة مفتوحة المصدر لتعريب الألعاب بلهجات عربية حيّة بدون مودات وبأعلى أمان تقني وقانوني.",
      productTitle: "المنصة",
      resourcesTitle: "الموارد",
      legalNote:
        "لا تستضيف هذه المنصة أي ملفات ألعاب أصلية أو أصول محمية بحقوق النشر. جميع العلامات التجارية وأسماء الألعاب ملك لأصحابها.",
      license: "رخصة MIT",
      copyright: "Game Translation Lab — مشروع مفتوح المصدر",
    },
  },
  en: {
    brandName: "Game Translation Lab",
    brandSub: "استوديو ترجمة الألعاب",
    nav: {
      home: "Home",
      library: "Library",
      downloads: "Downloads",
      publish: "Publish",
      github: "GitHub",
      langSwitch: "العربية",
      langSwitchTitle: "التبديل إلى العربية (RTL)",
      themeLight: "Light mode",
      themeDark: "Dark mode",
      menu: "Menu",
    },
    hero: {
      eyebrow: "Open Source · Zero Mods · Zero FPS Impact",
      titleStart: "Localize games into",
      titleAccent: "Arabic & dialects",
      titleEnd: "with zero performance loss",
      subtitle:
        "An end-to-end suite to extract game text read-only, assign 12 editable Arabic dialects per character and place, and ship safe binary-diff patches — with no runtime mod loader.",
      ctaDownload: "Download Studio & Installer",
      ctaLibrary: "Browse Translation Library",
      badgeZeroMod: "No BepInEx or mod loaders",
      badgeZeroFps: "Zero FPS overhead",
      badgeBinaryDiff: "Binary diffs only",
      statPacks: "Translation packs",
      statGames: "Supported games",
      statDownloads: "Downloads",
      statEngines: "Game engines",
      demoNote: "Showing local demo seed data (no PostgreSQL database connected)",
      compareTitle: "Why native direct localization?",
      compareSubtitle: "Compared with runtime mod loaders during gameplay",
      compareNativeLabel: "Game Translation Lab",
      compareNativeBadge: "Recommended",
      compareNativeItems: [
        "Direct patch on language assets — zero CPU/RAM runtime hook overhead",
        "Original English stays intact with verified 1-click restore",
        "SHA-256 verified binary diffs never distribute original game files",
      ],
      compareModLabel: "Traditional mod loaders",
      compareModBadge: "Runtime cost",
      compareModItems: [
        "Injects DLL loaders and runtime hooks running every frame",
        "Can break after minor game updates or reduce frame pacing",
        "Redistributing full modified assets risks copyright issues",
      ],
    },
    downloads: {
      eyebrow: "Latest Windows Release",
      title: "Download the official desktop apps",
      subtitle:
        "Two lightweight, MIT-licensed Rust applications: Studio for translators and creators, Installer for players to install updates and restore originals safely.",
      version: "Version",
      size: "Size",
      downloads: "Downloads",
      published: "Published",
      checksum: "SHA-256",
      copy: "Copy",
      copied: "Copied",
      releaseNotes: "GitHub Release Notes",
      checksumFile: "SHA256SUMS.txt",
      fallbackNote: "Showing direct fallback download links because the GitHub API could not be reached right now.",
      studio: {
        name: "Game Translation Lab",
        role: "For translators & localization creators",
        file: "game-translation-lab.exe",
        cta: "Download Studio",
        highlights: [
          "Read-only text extraction that never modifies the source game folder",
          "Auto cast & wiki discovery + 12 editable Arabic dialect presets",
          "Turbo workers, Cloud Batch API & external agent TSV pack bridge",
          "Export ZIP archives or publish directly to the catalog in 1 click",
        ],
      },
      installer: {
        name: "Game Language Installer",
        role: "For players — safe 1-click install",
        file: "game-language-installer.exe",
        cta: "Download Installer",
        highlights: [
          "Auto-detects Steam, Xbox Game Pass, EA App & GOG libraries",
          "Matches exact game builds to prevent incompatible patches",
          "Transactional install with SHA-256 verification & backups",
          "One-click restore of original files and update notifications",
        ],
      },
      requirementsTitle: "System requirements",
      requirementsText: "Windows 10 / 11 (64-bit) — portable binaries, no complex setup required.",
      smartScreenTitle: "Windows SmartScreen notice",
      smartScreenText:
        "These open-source MIT builds are currently unsigned. If Windows SmartScreen appears, choose More info → Run anyway. Verify file integrity with SHA256SUMS.txt.",
    },
    featured: {
      eyebrow: "Community Library",
      title: "Featured translation packs",
      subtitle: "Ready to download directly as ZIP or install automatically with Game Language Installer.",
      viewAll: "Browse all translations",
      empty: "No packs published yet. Upload the first pack from the Publish console.",
    },
    workflow: {
      eyebrow: "How it works",
      title: "From raw game files to living Arabic dialects in 6 steps",
      subtitle: "A structured pipeline built to preserve character voice and game integrity end to end.",
      steps: [
        {
          num: "01",
          title: "Read-only extraction",
          desc: "Scan and extract text without ever altering the original game folder.",
          detail: "Supports major engines plus standalone JSON, CSV, PO, XML, INI, and LANG files.",
        },
        {
          num: "02",
          title: "Discover cast & lore",
          desc: "Automatically pulls character and faction context from Fandom/Wikipedia.",
          detail: "Only sends the game title to build grounded tone and glossary rules.",
        },
        {
          num: "03",
          title: "Assign 12 dialects",
          desc: "Priority chain: character ↔ group ↔ place ↔ single line.",
          detail: "Caravans speak Levantine, pirates speak Alexandrian, kings speak Classical Arabic.",
        },
        {
          num: "04",
          title: "Translate & QA loop",
          desc: "Scene-by-scene AI translation with up to 3 automated QA/fix retries.",
          detail: "Protects placeholders, color codes, formatting tags, and glossary terms.",
        },
        {
          num: "05",
          title: "Flexible AI providers",
          desc: "Run locally or in the cloud across 6 supported model providers.",
          detail: "LM Studio, Ollama, Gemini, NVIDIA NIM, OpenAI-Compatible, and Anthropic.",
        },
        {
          num: "06",
          title: "Pack, publish & install",
          desc: "SHA-256 verified binary diffs plus optional Amiri Arabic font.",
          detail: "Export ZIP or publish to this web catalog for instant Installer delivery.",
        },
      ],
    },
    dialectsSection: {
      eyebrow: "Expressive Localization",
      title: "12 editable Arabic dialect presets",
      subtitle:
        "Instead of flat one-voice machine translation, every character, faction, and region speaks with authentic personality.",
      rolesLabel: "Suggested roles",
    },
    enginesSection: {
      eyebrow: "Engine Support",
      title: "Supported game engines",
      subtitle: "Practical direct localization support for popular indie and AAA engines.",
      unsupportedTitle: "Currently unsupported formats (full transparency)",
      unsupportedItems: [
        "Oodle-compressed Unreal .pak archives (detected only; zlib & uncompressed supported)",
        "Unreal IoStore containers (.utoc / .ucas)",
        "Unity Addressables compressed with LZMA",
        "Compiled Ren'Py archives and bytecode (.rpa / .rpyc)",
        "Compiled Godot binary .translation resources",
      ],
    },
    trust: {
      title: "Built for legal & technical safety",
      items: [
        {
          title: "Binary diffs only",
          desc: "No pack ever distributes original copyrighted game assets — only hash-bound diffs.",
        },
        {
          title: "Zero runtime overhead",
          desc: "No background hooks, DLL injectors, or frame-time penalty while playing.",
        },
        {
          title: "Verified backups",
          desc: "Transactional installs with SHA-256 checks and 1-click restoration of originals.",
        },
        {
          title: "MIT open source",
          desc: "Studio, Installer, and this web platform are fully auditable on GitHub.",
        },
      ],
    },
    pack: {
      version: "v",
      files: "files",
      patches: "patches",
      characters: "characters",
      downloads: "downloads",
      size: "Size",
      author: "By",
      build: "Game build",
      updated: "Updated",
      downloadZip: "Download ZIP",
      details: "View details",
      demoBadge: "Demo",
      featuredBadge: "Featured",
      multiDialect: "Multi-dialect",
      unknownEngine: "Text / Custom",
    },
    library: {
      eyebrow: "Translation Library",
      title: "Browse available Arabic packs",
      subtitle: "Search and filter by engine, locale, or dialect, then download ZIP directly or install via the desktop app.",
      searchPlaceholder: "Search game titles, tags, or dialects...",
      allEngines: "All engines",
      allLocales: "All locales",
      allDialects: "All dialects",
      sortUpdated: "Recently updated",
      sortDownloads: "Most downloaded",
      sortNewest: "Newest",
      sortTitle: "Title (A–Z)",
      clearFilters: "Clear filters",
      resultsCount: "packs found",
      loading: "Loading packs...",
      emptyTitle: "No matching packs",
      emptySubtitle: "Try adjusting your search query or clearing active filters.",
      errorText: "Could not load the library right now. Please try again.",
      prev: "Previous",
      next: "Next",
      pageOf: "Page {page} of {total}",
      demoBannerTitle: "Demo Mode Active",
      demoBannerText:
        "No DATABASE_URL is configured on this server. Displayed packs are sample entries with valid downloadable ZIP archives for local verification.",
      publishCta: "Publish a pack",
    },
    detail: {
      backToLibrary: "Back to library",
      downloadLatest: "Download latest ZIP",
      installGuideTitle: "Install with Game Language Installer",
      installSteps: [
        "Download game-language-installer.exe from the Downloads section and launch it on Windows.",
        "The installer auto-detects games across Steam, Xbox Game Pass, EA App, and GOG.",
        "Select the game and click Install — or load the downloaded ZIP file manually.",
        "To revert cleanly at any time, click Restore Originals.",
      ],
      checksumTitle: "SHA-256 Checksum",
      metadataTitle: "Pack metadata",
      gameId: "Game ID",
      packId: "Pack ID",
      engine: "Engine",
      locale: "Locale",
      dialect: "Primary dialect",
      release: "Release label",
      gameBuild: "Target game build",
      author: "Author",
      tags: "Tags",
      charactersTitle: "Cast & dialect assignments",
      charactersEmpty: "This manifest does not include a separate character table.",
      characterName: "Character",
      characterRole: "Role / notes",
      characterDialect: "Dialect",
      filesTitle: "Files & binary patches",
      filesPath: "Relative game path",
      filesType: "Type",
      filesSize: "Size",
      filesHash: "SHA-256",
      typePatch: "Binary patch",
      typeNew: "New file",
      versionsTitle: "Version history",
      versionsVersion: "Version",
      versionsRelease: "Release",
      versionsBuild: "Game build",
      versionsSize: "Size",
      versionsDownloads: "Downloads",
      versionsDate: "Published",
      versionsAction: "Archive",
      download: "Download",
    },
    publish: {
      eyebrow: "Publish Console",
      title: "Publish a translation pack",
      subtitle: "Upload a validated ZIP archive directly from the browser or connect Game Translation Lab to this catalog.",
      demoWarningTitle: "Publishing disabled (Demo Mode)",
      demoWarningText:
        "Configure DATABASE_URL (e.g. Neon Postgres) and CATALOG_PUBLISH_TOKEN on the server to enable persistent uploads.",
      disabledTitle: "Publish token not configured",
      disabledText: "Set CATALOG_PUBLISH_TOKEN in your server environment to enable web and desktop publishing.",
      formTitle: "Web ZIP upload",
      formSubtitle: "Maximum archive size is 4.4 MB for Vercel Function uploads.",
      dropTitle: "Drop a .zip pack here or click to browse",
      dropHint: "Archive must include a valid manifest.json (schema_version = 1)",
      selectedFile: "Selected file",
      removeFile: "Remove",
      tokenLabel: "Publish token (Bearer)",
      tokenPlaceholder: "Enter CATALOG_PUBLISH_TOKEN",
      tokenHint: "Never persisted in localStorage — sent only with this request.",
      engineLabel: "Game engine (optional)",
      enginePlaceholder: "e.g. Unity, Unreal, Godot",
      authorLabel: "Author / team name (optional)",
      authorPlaceholder: "e.g. Arabic Localization Team",
      descLabel: "Short description (optional)",
      descPlaceholder: "What does this pack cover? Dialects, fonts, compatibility notes...",
      tagsLabel: "Tags (optional, comma-separated)",
      tagsPlaceholder: "rpg, story, multi-dialect",
      submit: "Validate & publish pack",
      submitting: "Validating & uploading...",
      fileRequired: "Please choose a .zip file first.",
      fileTooLarge: "File exceeds the 4.4 MB upload limit.",
      fileTypeInvalid: "Only .zip archives are accepted.",
      tokenRequired: "Please enter the Bearer publish token.",
      successTitle: "Pack published successfully!",
      successText: "Your pack is now live in the web library and available to Game Language Installer.",
      openPack: "Open pack page",
      uploadAnother: "Upload another pack",
      genericError: "Failed to publish the pack.",
      studioTitle: "Connect Studio & Installer",
      studioSubtitle: "Point both desktop apps to this deployment's HTTPS origin.",
      catalogUrlLabel: "Catalog URL",
      endpointsLabel: "Desktop-compatible endpoints",
      studioSteps: [
        "Open Game Translation Lab and switch to the Publish tab.",
        "Paste the Catalog URL above and enter your CATALOG_PUBLISH_TOKEN.",
        "Publish after exporting — Game Language Installer detects updates automatically.",
      ],
    },
    footer: {
      tagline: "Open-source platform for expressive, zero-mod Arabic game localization with binary-diff safety.",
      productTitle: "Platform",
      resourcesTitle: "Resources",
      legalNote:
        "This site never hosts original copyrighted game files or assets. All game titles and trademarks belong to their respective owners.",
      license: "MIT License",
      copyright: "Game Translation Lab — Open Source",
    },
  },
};
