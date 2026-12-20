"""Registry of supported game engines with ease ratings and Arabic localization guides."""

from __future__ import annotations

from .models import EngineInfo

ENGINES: dict[str, EngineInfo] = {
    "loose_text": EngineInfo(
        id="loose_text",
        name_en="Loose Text Files (JSON / CSV / XML / PO / INI / LANG)",
        name_ar="ملفات نصية صريحة",
        ease_score=5.0,
        ease_label_ar="سهل جداً",
        ease_tier="very_easy",
        supports_new_language="yes",
        new_language_note_ar="يمكن غالباً إنشاء ملف لغة جديدة مثل ar مباشرة، أو استبدال ملف لغة غير مستخدمة.",
        native_arabic_rtl="partial",
        default_shaping_required=False,
        formats=["JSON", "CSV", "XML", "PO", "INI", "LANG"],
        summary_ar="الأسهل على الإطلاق: النصوص محفوظة مباشرة كملفات مقروءة بدون أرشيفات أو تشفير.",
        details_ar=(
            "تستخدم العديد من الألعاب المستقلة وألعاب الإدارة والاستراتيجية مجلدات نصية واضحة مثل lang أو localization "
            "تضم ملفات JSON أو CSV أو XML أو PO أو LANG. يتيح الاستوديو استخراجها وتصديرها واستيرادها وحقنها مباشرة "
            "مع الاحتفاظ بنسخة احتياطية كاملة لكل ملف."
        ),
        tips_ar=[
            "افحص أولاً ما إذا كانت اللعبة تقرأ ملفاً عربياً جديداً تلقائياً قبل استبدال لغة موجودة.",
            "بعض الألعاب تدعم العربية المنطقية مباشرة، والبعض الآخر يحتاج لتفعيل التشكيل والعكس البصري.",
            "حافظ دائماً على ترميز UTF-8 وبقاء المتغيرات مثل {0} و %s كما هي.",
        ],
    ),
    "renpy": EngineInfo(
        id="renpy",
        name_en="Ren'Py Visual Novel Engine",
        name_ar="محرك Ren'Py",
        ease_score=5.0,
        ease_label_ar="سهل جداً",
        ease_tier="very_easy",
        supports_new_language="yes",
        new_language_note_ar="يدعم إنشاء مجلد لغة جديدة داخل game/tl/arabic/ بسهولة تامة ودون لمس الملفات الأصلية.",
        native_arabic_rtl="partial",
        default_shaping_required=False,
        formats=["RPY", "PO"],
        summary_ar="مثالي للتعريب: نظام ترجمة مدمج يدعم إضافة اللغة العربية كمجلد مستقل تماماً.",
        details_ar=(
            "يوفر محرك Ren'Py بنية ترجمة قياسية تحت مجلد game/tl/<language>/ تعتمد على ملفات .rpy نصية بسيطة. "
            "يمكن للاستوديو قراءة اللغات الحالية أو توليد ملفات اللغة العربية الجديدة arabic مع حفظ المتغيرات "
            "داخل الأقواس المربعة والوسوم."
        ),
        tips_ar=[
            "يفضّل إنشاء لغة جديدة باسم arabic بدلاً من استبدال لغة أخرى.",
            "في الإصدارات الحديثة (Ren'Py 8+) يتوفر دعم أفضل للخطوط العربية وRTL عند ضبط خط SIL OFL 1.1.",
            "تحقق من بقاء تعبيرات مثل [player_name] ووسوم مثل {b} و {i} دون تعديل.",
        ],
    ),
    "rpgmaker": EngineInfo(
        id="rpgmaker",
        name_en="RPG Maker MV / MZ",
        name_ar="محرك RPG Maker MV / MZ",
        ease_score=4.5,
        ease_label_ar="سهل",
        ease_tier="easy",
        supports_new_language="no",
        new_language_note_ar="لا يوجد نظام لغات متعدد مدمج افتراضياً؛ تُعدَّل ملفات data/ أو www/data/ مباشرة بعد أخذ نسخة احتياطية.",
        native_arabic_rtl="no",
        default_shaping_required=True,
        formats=["JSON"],
        summary_ar="نصوص اللعبة كلها في ملفات JSON واضحة، مع الحاجة لتشكيل العربية وضبط الخط فقط.",
        details_ar=(
            "تُخزَّن جميع المحادثات والأوصاف والقوائم في RPG Maker MV/MZ داخل ملفات JSON مثل System.json و Actors.json "
            "و Items.json و Map*.json. يستطيع الاستوديو استخراج الحوارات (الأوامر 401 و 102 و 405) وقواعد البيانات وإعادة "
            "حقنها بدقة عالية مع تشكيل تلقائي لليمين إلى اليسار."
        ),
        tips_ar=[
            "فعّل التشكيل العربي والعكس البصري عند الحقن إذا لم تكن اللعبة تستخدم إضافة BiDi.",
            "حافظ على أكواد التحكم مثل \\V[1] و \\N[2] و \\C[3] كما هي داخل الجملة.",
            "احرص على ألا يتجاوز السطر عرض نافذة الحوار داخل اللعبة لتفادي القص.",
        ],
    ),
    "godot": EngineInfo(
        id="godot",
        name_en="Godot Engine (3 & 4)",
        name_ar="محرك Godot",
        ease_score=4.0,
        ease_label_ar="سهل",
        ease_tier="easy",
        supports_new_language="yes",
        new_language_note_ar="يمكن إضافة عمود ar في ملفات CSV أو إنشاء ملف ar.po جديد عند توفر ملفات ترجمة خارجية.",
        native_arabic_rtl="yes",
        default_shaping_required=False,
        formats=["PCK", "PO", "CSV", "TRANSLATION"],
        summary_ar="Godot 4 يدعم العربية وRTL أصلياً عبر HarfBuzz؛ والملفات النصية قياسية جداً.",
        details_ar=(
            "تعتمد ألعاب Godot عادة على ملفات .po أو .csv متعددة الأعمدة أو .translation (مفكوكة أو داخل أرشيف .pck). "
            "يقرأ الاستوديو ترويسة أرشيفات GDPC لمعاينة المحتوى، ويستخرج ويحقن ملفات .po و .csv مباشرة مع إمكانية "
            "إضافة عمود أو ملف لغة عربية جديدة."
        ),
        tips_ar=[
            "في Godot 4 عطّل التشكيل اليدوي لأن المحرك يشكل العربية ويدعم RTL تلقائياً.",
            "في Godot 3 فعّل التشكيل اليدوي وعكس الأسطر قبل الحقن.",
            "إذا كانت الملفات مضغوطة داخل .pck فقط، فستحتاج لفك الأرشيف أو تعديل ملفات الترجمة الخارجية.",
        ],
    ),
    "unity": EngineInfo(
        id="unity",
        name_en="Unity (Mono / IL2CPP)",
        name_ar="محرك Unity",
        ease_score=3.0,
        ease_label_ar="متوسط",
        ease_tier="medium",
        supports_new_language="no",
        new_language_note_ar="غالباً ما تكون قائمة اللغات ثابتة في الكود، لذا يُنصح باستبدال خانة لغة غير مستخدمة تملك حزمة خط معزولة مثل RU.",
        native_arabic_rtl="no",
        default_shaping_required=True,
        formats=["ASSETS", "BUNDLE", "JSON", "XML", "CSV", "PO"],
        summary_ar="شائع جداً في ألعاب Indie؛ يتطلب استبدال خانة لغة مع تشكيل مسبق وحقن خط SDF.",
        details_ar=(
            "تخزّن ألعاب Unity نصوصها إما في TextAssets غير مشفرة داخل resources.assets، أو ملفات في StreamingAssets، "
            "أو صيغ مخصصة/مشفرة تحتاج إلى ملف تعريف لعبة (Game Profile) مثل Hollow Knight: Silksong. يدعم الاستوديو "
            "استبدال خانة لغة دون لمس الإنجليزية مع تشكيل Presentation Forms-B والتفاف مناسب لعرض الصناديق."
        ),
        tips_ar=[
            "فضّل استبدال لغة لها حزمة خط معزولة مثل RU أو KO لحماية الإنجليزية 100%.",
            "فعّل التشكيل العربي والعكس البصري دائماً مع TextMeshPro القياسي.",
            "اضبط عرض السطر حسب الصندوق: ~24 حرفاً للقوائم والأدوات الضيقة و ~38 حرفاً للحوارات العريضة.",
        ],
    ),
    "unreal": EngineInfo(
        id="unreal",
        name_en="Unreal Engine (4 / 5)",
        name_ar="محرك Unreal Engine",
        ease_score=2.5,
        ease_label_ar="متقدم",
        ease_tier="hard",
        supports_new_language="partial",
        new_language_note_ar="يمكن إنشاء مجلد لغة ar بجانب ملفات .locres الخارجية، أو الحزم داخل ~mods بصيغة _P.pak حسب إعداد اللعبة.",
        native_arabic_rtl="yes",
        default_shaping_required=False,
        formats=["LOCRES", "PO", "PAK", "UTOC"],
        summary_ar="يدعم العربية أصلياً غالباً، لكن استخراج وحزم ملفات .pak و .locres يتطلب دقة.",
        details_ar=(
            "تستخدم ألعاب Unreal Engine ملفات .locres الثنائية لحفظ جداول الترجمة، إما ظاهرة داخل Content/Localization/ "
            "أو داخل أرشيفات .pak و .utoc. يحتوي الاستوديو على محلّل ومُعيد بناء مدمج لملفات .locres (الإصدارين v2 و v3) "
            "يحافظ على بصمات المفاتيح ويعيد بناء النصوص بترميز UTF-16-LE بشكل آمن."
        ),
        tips_ar=[
            "تحقق أولاً مما إذا كانت ملفات .locres مفكوكة أم داخل أرشيفات .pak أو IoStore (.utoc).",
            "معظم ألعاب UE4.21+ و UE5 تدعم HarfBuzz/ICU أصلياً فلا تحتاج تشكيلاً يدوياً.",
            "الأسلوب الأنضف للتوزيع هو وضع التعديلات في مجلد ~mods كملف باتش _P.pak دون تعديل الملفات الأصلية.",
        ],
    ),
    "custom": EngineInfo(
        id="custom",
        name_en="Custom / Proprietary Engine",
        name_ar="محرك خاص أو غير قياسي",
        ease_score=1.0,
        ease_label_ar="صعب",
        ease_tier="very_hard",
        supports_new_language="no",
        new_language_note_ar="يعتمد على بنية اللعبة نفسها؛ يحتاج عادة إلى فحص يدوي أو ملف تعريف (Profile) مخصص.",
        native_arabic_rtl="no",
        default_shaping_required=False,
        formats=["CUSTOM", "BIN", "DAT", "LANG"],
        summary_ar="أرشيفات مغلقة أو صيغ خاصة أو ألعاب محمية تحتاج دراسة منفصلة وأدوات مجتمع.",
        details_ar=(
            "عندما لا يتطابق مجلد اللعبة مع أي محرك قياسي أو لا يحتوي ملفات نصية مكشوفة، يصنّفه الاستوديو كمحرك خاص. "
            "يمكنك في هذه الحالة مراجعة قائمة الملفات المرشحة، أو إضافة Profile جديد داخل مجلد profiles/ لدعم اللعبة "
            "بشكل نظيف لاحقاً."
        ),
        tips_ar=[
            "تجنب تعديل ألعاب الأونلاين المحمية بأنظمة Anti-Cheat مثل EAC أو BattlEye.",
            "ابحث عن ملفات خارجية بامتداد .lang أو .json أو .xml فقد تظل قابلة للتعريب مباشرة.",
            "يمكن تحويل أي اكتشاف جديد للعبة إلى ملف تعريف قابل لإعادة الاستخدام في profiles/.",
        ],
    ),
}


def get_engine(engine_id: str) -> EngineInfo:
    return ENGINES.get(engine_id, ENGINES["custom"])


def list_engines() -> list[EngineInfo]:
    """Return all supported engines sorted from easiest to hardest."""
    return sorted(ENGINES.values(), key=lambda e: (-e.ease_score, e.name_en))
