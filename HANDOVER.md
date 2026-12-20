# Game Localization Studio — Project Handover

> ملف تسليم (Handover) لمشروع بناء **استوديو متكامل لتعريب الألعاب (نصوص + دبلجة صوتية باللهجات والمشاعر)** بدون مودات تؤثر على الأداء.

---

## 1. ملخص المشروع والفلسفة الأساسية

الهدف هو بناء تطبيق استوديو محلي (**Game Localization Studio**) يجمع في واجهة واحدة بين:
1. **تعريب النصوص والخطوط** للألعاب (باستبدال خانة لغة غير مستخدمة داخل أصول اللعبة الأصلية بدون مودات أو لاج).
2. **الدبلجة الصوتية التعبيرية (Expressive Arabic Voice Dubbing)** لألعاب مثل **It Takes Two** وغيرها (باستبدال لغة صوتية غير مستخدمة مثل الفرنسية أو اليابانية بملفات صوت عربية، مع الحفاظ على اللغة الإنجليزية سليمة 100%).

### القواعد المتفق عليها مع المستخدم
- **التكييف الطبيعي لا الترجمة الحرفية:** استبدال الجملة الإنجليزية بجملة عربية تعطي **نفس المعنى ونفس المشاعر ونفس النبرة وفي نفس التوقيت (Isochrony)**، وليس ترجمة حرفية.
- **مبدأ الأصوات في الدبلجة:** ليس مطلوباً استنساخ خامة الصوت الإنجليزي للممثل الأصلي، بل الأهم هو **صوت عربي مناسب للشخصية باللهجة المطلوبة وبنفس نبرة الصوت والمشاعر والتوقيت**.
- **سياسة الأسماء والقوائم (في تعريب النصوص):**
  - القوائم والأزرار وعناوين الأدوات والشخصيات والمناطق تبقى بالإنجليزية (`_NAME`, `_TITLE`, `_LOC`, `NAME_*`, `INV_NAME_*`) لتسهيل البحث عن الشروحات والأدلة.
  - الأسماء داخل الجمل العربية تُكتب **بالحروف العربية حسب النطق الصحيح** (مثل: `هورنيت`، `روزاريز`، `بون بوتوم`، `فارلوم`).
  - توزيع لهجات واضح حسب كل شخصية (مصري، إسكندراني، شامي، شعبي دافئ، عربية مباشرة واضحة للأوصاف).

---

## 2. الموارد والبيئة المتاحة لدى المستخدم

### الجهاز والبيئة المحلية
- **النظام:** Windows 11
- **المعالج الرسومي:** `NVIDIA GeForce RTX 5050 Laptop GPU` (**8 GB VRAM**)
- **Python:** `3.13` (مثبت عليه بالفعل `numpy`, `pillow`, `scipy`, `pyinstaller`, `tkinter`)

### النماذج النصية المحلية (LM Studio — مجلد `E:\work\lm models`)
تعمل عبر OpenAI-compatible Local Server (`http://localhost:1234/v1`):
- `Qwen3.5-9B-Q4_K_M.gguf` (5.24 GB) — **النموذج المحلي الأساسي** للغة العربية واللهجات والالتزام بـ JSON.
- `Qwen3-8B-Q4_K_M.gguf` (5.11 GB)
- `gemma-4-E4B-it-Q4_K_M.gguf` (4.97 GB)
- `Qwen3-Embedding-4B-Q4_K_M.gguf` (2.33 GB) — للبحث الدلالي وتوحيد قاموس المصطلحات (Glossary).

### الموارد السحابية المتاحة
- **OpenRouter API (لدى المستخدم رصيد):** الأفضل لتكييف الحوارات الدرامية والكوميدية التي تحتاج دقة عالية في اللهجة والمشاعر والالتزام بعدد الكلمات/الثواني.
- **Google Colab (لدى المستخدم 200 Compute Units ≈ 80–100 ساعة على L4 24GB أو 20–30 ساعة على A100 40GB):** يُستخدم كـ **محرك معالجة صوتية ثقيلة عن بُعد** لتجنب تحميل نماذج ضخمة أو استهلاك جهاز المستخدم أثناء توليد آلاف المقاطع الصوتية وفحص QA، عبر ملفات تبادل (`dub_job.zip` → `dub_output.zip`).

### أدوات ومشاريع مرجعية جاهزة على الجهاز
1. **إضافة التعريب العالمية (Plugin):**
   - المسار: `C:\Users\asus\.gemini\config\plugins\game-arabic-localizer\`
   - GitHub: `https://github.com/HossamAbdelraof/game-arabic-localizer`
   - تحتوي على: `rules/AGENTS.md`، `skills/game-arabic-localizer/SKILL.md`، وأدوات `find_game.py` و`arabic_shaper.py`، وأدلة هندسة الخطوط والـ SDF واللهجات.
2. **مشروع تعريب Silksong المكتمل (مرجع عملي للتنفيذ):**
   - المسار: `C:\Users\asus\.gemini\antigravity\scratch\silksong-arabic\`
   - GitHub: `https://github.com/HossamAbdelraof/silksong-arabic`
   - يحتوي على: `scripts/unity_io.py`, `scripts/build_arabic_font.py`, `scripts/apply_patch.py`, `scripts/transliterate_names.py`, `installer/SilksongArabicSetup.py`.

---

## 3. المعمارية التقنية لمنظومة الصوت والنصوص

```text
[Original Audio + Subtitles]
   │
   ▼ (1. Scene Fingerprint — Colab / Local)
Faster-Whisper / Silero VAD (توقيت + سكتات) + emotion2vec+ / SenseVoiceSmall + RMS/Pitch
   │  ==> Line Card: {speaker, dialect, emotion, intensity 1..5, duration_sec, word_budget}
   ▼ (2. Dialect & Timing Adaptation)
OpenRouter / LM Studio (Qwen3.5-9B) -> نص عربي باللهجة + تشكيل جزئي للنطق + نفس السكتات والمدة
   │
   ├──► (3A. Batch TTS — ~90% من الحوارات)
   │     Emotion Reference Bank (5-6 عينات مشاعر لكل شخصية)
   │     ──► Chatterbox Multilingual (+ Egyptian LoRAs) / XTTS-v2 (EGTTS-V0.1) / CosyVoice 2-3
   │
   └──► (3B. Hero Cutscenes / صراخ / ضحك — ~10%)
         تسجيل ميكروفون سريع بصوت المستخدم بالانفعال والتوقيت
         ──► Seed-VC (يحول الصوت لخامة الشخصية مع حفظ 100% من التمثيل والتوقيت)
   │
   ▼ (4. Automated QA + Studio A/B Review)
Duration Ratio (0.85x-1.15x + mild time-stretch) + Faster-Whisper ASR Back-Check + LUFS Match
   │
   ▼ (5. Mod-Free Game Export & Legal Setup)
- Text Games (Unity/Godot/etc.): Language-slot replacement + OFL 1.1 SDF Font
- Audio Games (UE4 + Wwise e.g. It Takes Two): FModel + vgmstream -> Wwise .wem -> ~mods\ArabicDub_P.pak
```

### تفاصيل النماذج الصوتية المقترحة للتجربة (على Colab أولاً)
- **توليد الصوت والمشاعر:**
  - `ResembleAI/chatterbox` (التحكم بدرجة الانفعال `exaggeration`) + نسخ عربية/مصرية مثل `NAMAA-Space/NAMAA-Egyptian-TTS`, `AliAbdallah/egyptian-arabic-tts-chatterbox`, `juliardi/chatterbox-multilingual-finetuned-arabic`
  - `coqui/XTTS-v2` + `OmarSamir/EGTTS-V0.1`
  - `FunAudioLLM/CosyVoice2-0.5B` (أو أحدث إصدارات CosyVoice)
- **نقل التمثيل الصوتي للمشاهد الصعبة:** `Plachtaa/seed-vc`
- **التحليل وفحص النطق:** `Systran/faster-whisper-large-v3-turbo` + `FunAudioLLM/SenseVoiceSmall` / `iic/emotion2vec_plus_large`
- **معالجة الصوت وضبط المدة والـ LUFS:** `ffmpeg` / `rubberband` / `pyloudnorm`

---

## 4. خطة التنفيذ المرحلية (Roadmap)

### المرحلة 0 (يُفضّل البدء بها فوراً): تجربة مقارنة الأصوات على Google Colab
- إنشاء **`colab_tts_benchmark.ipynb`** يستهلك أقل من 1 CU على كارت L4.
- اختبار 5 جمل تمثيلية متنوعة (غضب، سخرية، حماس، حزن، همس) بلهجات مختلفة (مصري، إسكندراني، شامي، عربية بسيطة) عبر:
  1. `Chatterbox Multilingual` (+ نماذج المصرية/العربية)
  2. `XTTS-v2` / `EGTTS-V0.1`
  3. `Seed-VC` (تحويل مقطع تمثيلي سريع إلى صوت شخصية)
- تشغيل فحص **Faster-Whisper** وقياس تطابق التوقيت على المخرجات ليسمع المستخدم العينات ويعتمد المحرك الأفضل قبل بناء الاستوديو حوله.

### المرحلة 1: نواة تطبيق الاستوديو (Local Web App — Python FastAPI + واجهة داكنة RTL/LTR)
- إدارة المشاريع وربطها بأداة `find_game.py`.
- محول موحّد للنماذج النصية (**OpenRouter** / **LM Studio** عبر API متوافق مع OpenAI).
- **جدول توزيع الشخصيات واللهجات (Character Casting Matrix)** + **بنك عينات المشاعر (Emotion Reference Bank)** لكل شخصية.
- **قاموس المصطلحات (Glossary)** مدعوم بـ `Qwen3-Embedding-4B` لتثبيت نطق الأسماء.

### المرحلة 2: وحدة تعريب النصوص (Text Localization Module)
- استيراد/تصدير جداول النصوص (JSON/XML/CSV).
- تكييف جماعي عبر OpenRouter / LM Studio مع قواعد الحفاظ على الوسوم والتنسيق متعدد الأسطر (`max_chars` للأطر الضيقة vs الواسعة).
- معاينة فورية لشكل السطور والخط وتوليد أداة تثبيت قانونية (بدون أصول اللعبة المحمية، وباستخدام خطوط SIL OFL 1.1).

### المرحلة 3: وحدة الدبلجة الصوتية وجسر Colab (Audio Dubbing Module)
- استيراد مجلد مقاطع `.wav`/`.wem` + ملفات الترجمة/الـ Subtitles.
- تصدير حزمة العمل **`dub_job.zip`** لتشغيلها على Google Colab Notebook (استخراج البصمة الشعورية والتوقيت + التكييف أو استخدام السكربت المعدّل + التوليد الجماعي + فحص QA + موازنة `LUFS`) ثم استيراد **`dub_output.zip`**.
- **شاشة مراجعة الجودة (A/B Review):**
  - مؤشر التوقيت (أخضر `0.85x–1.15x` / أصفر / أحمر) + تنبيهات أخطاء النطق من Whisper.
  - مشغل موجتين صوتيتين للمقارنة الفورية بين **الأصلي (A)** و**العربي (B)**.
  - زر **إعادة توليد** (بتعديل الانفعال/السرعة) + زر **تسجيل سريع بالميكروفون → Seed-VC** للمقاطع الصعبة.

### المرحلة 4: مشروع تجريبي كامل على لعبة *It Takes Two* (الفصل الأول — The Shed)
- فحص وتحديد مجلد اللعبة ومطابقة صيغة Wwise (`.pak` / `.bnk` / `.wem`) عبر `FModel` + `vgmstream`.
- استبدال لغة صوتية غير مستخدمة (مثل الفرنسية أو اليابانية) بالصوت العربي المضبوط توقيتاً وشعوراً.
- الحزم داخل `~mods\ItTakesTwo_ArabicDub_P.pak` (تأثير 0% على الأداء) واختبار مشهد البداية داخل اللعبة.

---

## 5. تعليمات للوكيل الجديد عند فتح المشروع
1. اقرأ هذا الملف بالكامل وألقِ نظرة سريعة على `C:\Users\asus\.gemini\config\plugins\game-arabic-localizer\skills\game-arabic-localizer\SKILL.md` للاستفادة من الأدوات الجاهزة.
2. اسأل المستخدم: هل نبدأ الآن ببناء **المرحلة 0 (`colab_tts_benchmark.ipynb` لتجربة وسماع أصوات المحركات على Colab)** أم يفضّل البدء بهيكل **المرحلة 1 (تطبيق الاستوديو)** مباشرة؟
3. التزم دائماً بقواعد حقوق النشر: لا تدرج أي ملفات ثنائية محمية من الألعاب (`.assets`, `.bundle`, `.pak`, `.wem` الأصلية) في مستودعات Git عامة، واستخدم خطوطاً مفتوحة المصدر (SIL OFL 1.1) لأي مخرجات قابلة للنشر.
