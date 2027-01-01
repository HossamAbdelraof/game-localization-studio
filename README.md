# Game Translation Lab

برنامجان لويندوز مكتوبان بـ Rust وخادم صغير:

| الجزء | الوظيفة |
|---|---|
| **Game Translation Lab** (`crates/lab-app`) | يستخرج نصوص اللعبة، يترجمها بنموذج لغوي حسب لهجة كل شخصية، تراجعها، ثم يرفع الحزمة إلى قاعدة البيانات |
| **Game Language Installer** (`crates/installer-app`) | يعرض الألعاب المثبتة وهل لها ترجمة أم لا، يحمّل الترجمة ويثبتها، ويستعيد الملفات الأصلية |
| **Catalog API** (`crates/catalog-api`) | يحفظ الحزم في PostgreSQL، محلياً أو على Vercel |
| **Web Portal & Catalog** (`site/`) | واجهة الويب (الصفحة الرئيسية، مكتبة الترجمات، صفحة النشر) مع نفس واجهة `/v1/packs` في نشر واحد على Vercel |

## التنزيل

آخر نسخة لويندوز (64-بت): [game-translation-lab.exe](https://github.com/HossamAbdelraof/game-localization-studio/releases/latest/download/game-translation-lab.exe) و[game-language-installer.exe](https://github.com/HossamAbdelraof/game-localization-studio/releases/latest/download/game-language-installer.exe). تتحدث تلقائياً مع كل push إلى `main`. التطبيقان غير موقّعين رقمياً، فقد يعرض ويندوز تحذير SmartScreen.

## التشغيل

```powershell
cargo run --release -p game-translation-lab
cargo run --release -p game-language-installer
```

الترجمة تحتاج نموذجاً عبر LM Studio (الافتراضي `http://127.0.0.1:1234/v1`) أو أي خدمة متوافقة مع OpenAI.

## خطوات العمل

1. **اللعبة:** اختر اللعبة ثم «استخراج النصوص». البرنامج يعرض المحرك والملفات التي يقرأ منها. يمكن استيراد ترجمة سابقة، ومنها `sheets.json` من استوديو بايثون.
2. **تعرّف على اللعبة:** يبحث عن الشخصيات في Fandom أو Wikipedia (يُرسل اسم اللعبة فقط)، وإن لم يجد wiki يطلب رابطه منك.
3. **اللهجات:** لهجة افتراضية، ثم لهجة لكل مجموعة أو شخصية.
4. **الترجمة:** الـ agent يترجم مشهداً مشهداً، يفحص كل سطر ويصلحه حتى 3 محاولات، ويسألك عندما لا يكون متأكداً.
5. **الحزمة والنشر:** «حفظ كملف ZIP» أو «رفع إلى قاعدة البيانات» باستخدام رمز النشر.
6. **المثبّت:** يتعرف على اللعبة بالاسم ويعرض «ترجمة متاحة» أو «غير مترجمة حتى الآن».

الحزمة لا تحمل ملفات اللعبة الأصلية: الملف الموجود في اللعبة يُنقل كفرق ثنائي مرتبط ببصمة الأصل، ولا يُثبَّت إلا على نفس الملف الأصلي.

## المحركات المدعومة

| المحرك | ما يقرأه ويبنيه |
|---|---|
| Unreal | `.locres` داخل `.pak` (v3 إلى v11، غير مشفّر)، مع استبدال الخطوط بخط أميري |
| Unity | TextAsset داخل `.assets` و bundles (LZ4)، وملفات `StreamingAssets`. ولعبة Silksong: الأوراق المشفّرة والخطوط |
| Godot | ملفات نصية خارجية، أو `.po` داخل `.pck` |
| Ren'Py | ملفات `.rpy`، وتُضاف العربية لغة جديدة في `game/tl` |
| RPG Maker MV / MZ | ملفات `data/*.json` والخط |
| ملفات نصية | JSON / CSV / XML / PO / INI / LANG، ومنها الجداول بعمود لكل لغة |

ملفات `.pak` المضغوطة بـ Oodle (شائعة في ألعاب Unreal الحديثة) تُكتشف لكن لا تُقرأ: المدعوم zlib أو بلا ضغط.

غير مدعوم: أرشيفات IoStore و Addressables بضغط LZMA، وملفات `.rpa` و `.rpyc`، وملفات Godot المترجمة `.translation`.

## قاعدة البيانات وموقع الويب على Vercel

الاختيار المقترح هو **Neon Postgres** من Vercel Marketplace. لنشر الموقع الكامل (صفحة التعريف + مكتبة الترجمات + واجهة `/v1/packs`) انظر [site/README.md](site/README.md) (اضبط Root Directory على `site`). تبقى تفاصيل خادم Rust المستقل في [crates/catalog-api/README.md](crates/catalog-api/README.md). بعد النشر أضف المتغير `CATALOG_URL` في إعدادات GitHub Actions (`vars.CATALOG_URL`) ليُدمج تلقائياً في الإصدارات، أو ابنِ البرنامجين محلياً به:

```powershell
$env:CATALOG_URL = "https://YOUR-PROJECT.vercel.app"; cargo build --release --workspace
```

## الاختبارات

```powershell
cargo test --workspace
```

اختباران يحتاجان خدمة خارجية ولا يعملان تلقائياً: الدورة الكاملة على PostgreSQL (`TEST_DATABASE_URL`) والترجمة بنموذج حقيقي (`LAB_TEST_MODEL`). شغّلهما بإضافة `-- --ignored`.

## مرجع بايثون

`app.py` و`core/` و`adapters/` و`web/` هي النسخة التجريبية الأولى، وتبقى مرجعاً لما لم يُنقل بعد. تعمل بالأمر `python app.py` على `http://127.0.0.1:8765`.

اقرأ أيضاً: [دليل المستخدم المصوّر](docs/USER_MANUAL.md)، [المعمارية](docs/ARCHITECTURE.md)، [صيغة الحزمة](docs/translation-pack.md)، [قواعد المشروع](AGENTS.md).
