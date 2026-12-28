"use strict";
// Game text is untrusted: it only ever reaches the page as text nodes and field values.
const { invoke } = window.__TAURI__.core;
const $ = (id) => document.getElementById(id);
const all = (selector, root = document) => [...root.querySelectorAll(selector)];

let view;
let games = null;
let models = [];
let busy = false;
let busyText = "";
let current = "home";
let packFrom = null;
let reportClosed = false;
/** null follows the last lookup; the user can open or close the wiki question. */
let askWiki = null;
let castTab = "cast";
/** The character whose sheet is open. */
let picked = "";
/** How many lines the active run started with, for the progress bar. */
let runTotal = 0;
const review = { filter: "all", speaker: "", page: 0, pages: 1, rows: [], total: 0, active: null };

/* ---------- language and small helpers ---------- */

const t = (ar, en) => (view.prefs.english ? en : ar);
const number = (n) => n.toLocaleString("en-US");
/** Keeps a Latin name or tag from reordering the Arabic sentence around it. */
const iso = (text) => `\u2068${text}\u2069`;
// Arabic forms: one, two, few (3-10), many (11-99), other.
const NOUNS = {
  line: [["سطر واحد", "سطران", "سطور", "سطراً", "سطر"], ["line", "lines"]],
  file: [["ملف واحد", "ملفان", "ملفات", "ملفاً", "ملف"], ["file", "files"]],
  character: [["شخصية واحدة", "شخصيتان", "شخصيات", "شخصية", "شخصية"], ["character", "characters"]],
  time: [["مرة واحدة", "مرتين", "مرات", "مرة", "مرة"], ["time", "times"]],
};
// The dual changes after a verb or verbal noun ("ترجمة سطرين", not "سطران").
const OBJECT_DUAL = { line: "سطرين", file: "ملفين", character: "شخصيتين", time: "مرتين" };
function count(n, noun, object = false) {
  const [ar, en] = NOUNS[noun];
  if (view.prefs.english) return `${number(n)} ${en[n === 1 ? 0 : 1]}`;
  if (n === 2 && object) return OBJECT_DUAL[noun];
  if (n === 1 || n === 2) return ar[n - 1];
  const form = { few: 2, many: 3 }[new Intl.PluralRules("ar").select(n)] ?? 4;
  return `${number(n)} ${ar[form]}`;
}

function h(tag, props = {}, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children.filter((child) => child != null && child !== false && child !== ""));
  return node;
}
const ltr = (text) => h("bdi", { dir: "ltr", textContent: text });
const option = (value, textContent) => h("option", { value, textContent });
const button = (textContent, onclick, props = {}) => h("button", { type: "button", textContent, onclick, ...props });
const listed = (items) => items.filter(Boolean).join(t("، ", ", "));
const same = (a, b) => a.trim().toLowerCase() === b.trim().toLowerCase();

/** Sets a field unless the user is typing in it. */
function fill(field, value) {
  if (document.activeElement !== field) field.value = value;
}

const fieldKey = (node) => node.id || node.ariaLabel || `${node.tagName} ${node.value || node.textContent}`;
/** Replaces a box's content but keeps keyboard focus, and unsaved typing, on the same control. */
function rebuild(box, ...nodes) {
  const fields = () => all("input, select, button, textarea, summary", box);
  const before = document.activeElement;
  const at = fields().indexOf(before);
  const key = at < 0 ? "" : fieldKey(before);
  const typed = at >= 0 && /^(text|textarea)$/.test(before.type) ? before.value : null;
  const top = box.scrollTop;
  box.replaceChildren(...nodes.filter(Boolean));
  box.scrollTop = top;
  if (at < 0) return;
  const after = fields().find((node) => fieldKey(node) === key);
  const target = after ?? fields()[Math.min(at, fields().length - 1)];
  if (!target) return;
  if (after && typed !== null) after.value = typed;
  target.focus({ preventScroll: true });
}

/* ---------- dialects ---------- */

// The bundled dialect files are named in Arabic; a custom one without an entry shows its id as words.
const ENGLISH_DIALECTS = {
  egyptian_cairene: "Plain Egyptian", egyptian_street: "Egyptian street", egyptian_warm: "Warm Egyptian (elders)", alexandrian: "Alexandrian", saidi: "Upper Egyptian (Saidi)",
  levantine: "Cheerful Levantine", gulf: "Gulf", maghrebi_light: "Light Maghrebi", modern_standard: "Plain standard Arabic", refined_arabic: "Refined Arabic",
  direct_arabic: "Direct, forceful Arabic", classical_dramatic: "Dramatic classical Arabic",
};
function accentName(id) {
  const accent = view.accents.find((a) => a.id === id);
  if (!accent) return t("غير محددة", "Not set");
  if (!view.prefs.english || !/[^\x00-\x7f]/.test(accent.name)) return accent.name;
  return ENGLISH_DIALECTS[id] ?? id.replaceAll("_", " ").replace(/^./, (c) => c.toUpperCase());
}

/** Each dialect keeps one colour everywhere. */
function toned(node, id) {
  const at = view.accents.findIndex((a) => a.id === id);
  if (at < 0) delete node.dataset.tone;
  else node.dataset.tone = String(at % 10);
  return node;
}
const tag = (id) => toned(h("span", { className: "tag", textContent: accentName(id) }), id);

function fillAccents(select, value, inherited) {
  select.replaceChildren(
    ...(inherited ? [option("", inherited)] : []),
    ...view.accents.map((a) => option(a.id, accentName(a.id))),
  );
  select.value = value;
  return select;
}

function priorityList(assigned) {
  const valid = (assigned?.priority ?? []).filter((s) => ["character", "group", "place"].includes(s));
  for (const s of ["character", "group", "place"]) {
    if (!valid.includes(s)) valid.push(s);
  }
  return valid;
}

/** The dialect a speaker gets and why, following the same order the app uses. */
function effectiveAccent(character, assigned) {
  const groups = assigned.group_accent_ids ?? {};
  const places = assigned.place_accent_ids ?? {};
  for (const scope of priorityList(assigned)) {
    if (scope === "character" && character?.accent) {
      return { id: character.accent, from: t("لهجة خاصة بالشخصية", "the character's own") };
    }
    if (scope === "group") {
      for (const g of character?.groups ?? []) {
        const id = groups[g] || groups[g.toLowerCase()];
        if (id) return { id, from: t(`من مجموعة ${iso(g)}`, `from group ${g}`) };
      }
    }
    if (scope === "place" && character?.place) {
      const id = places[character.place] || places[character.place.toLowerCase()];
      if (id) return { id, from: t(`من مكان ${iso(character.place)}`, `from place ${character.place}`) };
    }
  }
  return { id: assigned.default_accent_id, from: t("لهجة اللعبة", "the game's dialect") };
}

/* ---------- messages, errors, questions ---------- */

/** The line a "fix this first" message is about. */
let hintFor = null;
function say(text, detail = "") {
  hintFor = null;
  $("message").replaceChildren(...(text ? [text] : []), ...(detail ? [ltr(detail)] : []));
}

// Plain explanations for the technical errors the app reports.
const HINTS = [
  [/restore the original files first/, "في هذه اللعبة ترجمة مثبتة. افتح برنامج تثبيت اللغات واضغط «استعادة الملفات الأصلية»، ثم حاول مرة أخرى.", "A translation is installed in this game. Restore the original files in the language installer, then try again."],
  [/no model is loaded/, "لا يوجد نموذج محمّل في LM Studio. حمّل نموذجاً هناك ثم اضغط «البحث عن النماذج».", "No model is loaded in LM Studio. Load one there, then press Find models."],
  [/choose a translation model/, "اختر نموذج الترجمة من زر النموذج في أعلى النافذة.", "Choose a model with the model button at the top."],
  [/no selected line is waiting/, "لا يوجد سطر محدد ينتظر الترجمة.", "No selected line is waiting for translation."],
  [/this line is being translated/, "السطر تحت الترجمة الآن. انتظر حتى ينتهي.", "This line is being translated. Wait for it to finish."],
  [/no translatable lines/, "لا توجد في هذا الملف سطور يمكن ترجمتها.", "This file has no lines to translate."],
  [/unsupported text format|choose a JSON, CSV/, "صيغة الملف غير مدعومة. المدعوم: JSON وCSV وPO وXML وINI وLANG.", "This format is not supported. Use JSON, CSV, PO, XML, INI or LANG."],
  [/dialect file is missing/, "ملف اللهجة المختارة غير موجود. اختر لهجة أخرى من صفحة «الشخصيات».", "The chosen dialect file is missing. Pick another on the Characters step."],
  [/under a different name/, "هذا هو الملف الأصلي. احفظ النسخة باسم مختلف.", "That is the original file. Save the copy under another name."],
  [/choose a game first/, "اختر لعبة من خطوة «اللعبة» أولاً.", "Choose a game on the Game step first."],
  [/extract the game's text first/, "استخرج نصوص اللعبة من خطوة «اللعبة» أولاً.", "Extract the game's text on the Game step first."],
  [/no supported translation files|without loose text|no text was found/, "لم نجد في هذا المجلد نصوصاً يعرف البرنامج قراءتها. تأكد أنك اخترت مجلد اللعبة الرئيسي. وإذا كانت لديك ملفات مترجمة جاهزة فيمكنك بناء حزمة منها.", "No text this app can read was found in this folder. Check that you chose the game's main folder. If you already have translated files, you can pack those instead."],
  [/could not be read/, "عرفنا اللعبة، لكن نصوصها محفوظة بطريقة لا يقرؤها البرنامج بعد.", "The game was recognised, but its text is stored in a way this app cannot read yet."],
  [/game folder does not exist/, "المجلد لم يعد موجوداً. اختر مجلد اللعبة من جديد.", "The folder is no longer there. Choose the game folder again."],
  [/saved project is damaged/, "ملف المشروع المحفوظ لهذه اللعبة تالف. لم نغيّره حتى تتمكن من استعادته.", "The saved project for this game is damaged. It was left untouched so you can recover it."],
  [/no line has passed/, "ترجم سطراً واحداً على الأقل قبل بناء الحزمة.", "Translate at least one line before building the pack."],
  [/no line in (this file|these files) matches/, "لا يوجد في الملف أي سطر يطابق نصوص هذه اللعبة. تأكد أنه ملف اللعبة نفسها.", "Nothing in this file matches this game's text. Check that it belongs to the same game."],
  [/no top-level JSON|expected a JSON object|expected value|at line \d/, "محتوى الملف ليس JSON من مفاتيح ونصوص.", "The file is not a JSON map of keys and texts."],
  [/\b40[13]\b|token is required/, "الخادم رفض الدخول. راجع المفتاح أو رمز النشر.", "The server refused access. Check the key or publish token."],
  [/error sending request|unreachable|timed out/, "الخادم لا يرد. تأكد أنه يعمل وأن العنوان صحيح.", "The server does not answer. Check that it is running and the address is right."],
  [/inside a game folder/, "البرنامج لا يكتب داخل مجلدات الألعاب. اختر مكاناً آخر للحفظ.", "This app never writes into game folders. Choose another place to save."],
  [/no file named|several game files/, "لم نعرف مكان أحد الملفات داخل اللعبة. اسم كل ملف يجب أن يطابق ملفاً واحداً في اللعبة.", "One of the files could not be placed in the game. Each name must match exactly one game file."],
  [/identical to the original/, "أحد الملفات مطابق للأصل. إذا كانت اللعبة المثبتة مترجمة بالفعل فاختر مجلد الملفات الأصلية.", "One file is the same as the original. If the installed game is already translated, choose the originals folder."],
  [/too large|accepts up to/, "الحجم أكبر من المسموح.", "It is larger than the limit."],
  [/requires an https/, "النشر عبر الإنترنت يحتاج عنواناً يبدأ بـ https.", "Publishing over the internet needs an address that starts with https."],
  [/another operation|being translated/, "انتظر حتى تنتهي العملية الحالية ثم حاول مرة أخرى.", "Wait for the current operation to finish, then try again."],
];

function showError(title, detail) {
  const hint = HINTS.find(([pattern]) => pattern.test(detail));
  $("error-title").textContent = title;
  $("error-hint").textContent = hint ? t(hint[1], hint[2]) : t("افتح التفاصيل التقنية لمعرفة السبب.", "Open the technical details for the cause.");
  $("error-detail").textContent = detail;
  $("error-more").hidden = $("error-copy").hidden = !detail;
  $("error").hidden = false;
  say("");
}

/** Runs one operation at a time, with a visible busy state and one place for errors. */
async function run(text, failText, operation) {
  if (busy) return;
  busy = true;
  busyText = text;
  $("error").hidden = true;
  say("");
  renderStatus();
  try {
    await operation();
  } catch (error) {
    if (String(error) === "stopped by the user") say(t("أوقفت البحث.", "The search was stopped."));
    else showError(failText, String(error));
  } finally {
    busy = false;
    busyText = "";
    await refreshView();
    if (current === "review") await loadRows();
  }
}

async function refreshView() {
  view = await invoke("state");
  render();
}

/** A quick change that answers with the new state. */
async function change(command, args) {
  try {
    view = await invoke(command, args);
  } catch (error) {
    showError(t("تعذر حفظ التغيير", "The change could not be saved"), String(error));
  }
  render();
}
const savePrefs = (edit) => change("save_preferences", { prefs: { ...view.prefs, ...edit } });
const saveAssignments = (edit) => savePrefs({ accent_assignments: { ...view.prefs.accent_assignments, ...edit } });

async function ask(text, yes, no) {
  $("ask-text").textContent = text;
  $("ask-yes").textContent = yes;
  $("ask-no").textContent = no ?? t("إلغاء", "Cancel");
  $("ask").returnValue = "no";
  $("ask").showModal();
  await new Promise((done) => $("ask").addEventListener("close", done, { once: true }));
  return $("ask").returnValue === "yes";
}

const keepFile = async () =>
  !(view.file_mode && view.status.dirty) ||
  ask(t("لم تحفظ الملف المترجم بعد، وستفقد ترجمته إذا أكملت.", "The translated file is not saved yet. Its translation will be lost if you continue."), t("المتابعة بدون حفظ", "Continue without saving"));

/* ---------- rendering ---------- */

function go(page) {
  current = page;
  say("");
  render();
  if (page === "review") loadRows();
  document.querySelector(`#page-${page} h1:not([hidden])`)?.focus();
  if (page === "home" && !view.title) $("game-search").focus();
}

function translatePage() {
  const lang = view.prefs.english ? "en" : "ar";
  document.documentElement.lang = lang;
  document.documentElement.dir = view.prefs.english ? "ltr" : "rtl";
  for (const [suffix, apply] of [
    ["", (node, text) => (node.textContent = text)],
    ["-label", (node, text) => node.setAttribute("aria-label", text)],
    ["-hint", (node, text) => (node.placeholder = text)],
  ]) {
    all(`[data-${lang}${suffix}]`).forEach((node) => apply(node, node.getAttribute(`data-${lang}${suffix}`)));
  }
  $("language").textContent = view.prefs.english ? "العربية" : "English";
  $("language").lang = view.prefs.english ? "ar" : "en";
}

function render() {
  translatePage();
  all(".page").forEach((page) => (page.hidden = page.id !== `page-${current}`));
  all("#bar [data-page]").forEach((node) => {
    if (node.dataset.page === current) node.setAttribute("aria-current", "step");
    else node.removeAttribute("aria-current");
  });
  $("character-names").replaceChildren(...Object.keys(view.characters).map((name) => option(name, name)));
  renderGames();
  renderText();
  renderTypes();
  renderCast();
  renderPack();
  renderModel();
  renderStatus();
}

/* ---------- step 1: game ---------- */

function renderGames() {
  $("home-title").textContent = view.title || t("ابدأ بلعبة", "Start with a game");
  $("project").hidden = !view.title;
  $("picker-title").textContent = view.title ? t("لعبة أخرى", "Another game") : t("اختر اللعبة التي تريد ترجمتها", "Choose the game to translate");
  $("last-path").textContent = view.game_dir;
  $("open-last").hidden = $("last-path").hidden = !view.game_dir || Boolean(view.title);
  const query = $("game-search").value.trim().toLowerCase();
  const shown = (games ?? []).filter((game) => game.title.toLowerCase().includes(query));
  $("game-search").hidden = !games?.length;
  $("games-note").textContent =
    games === null ? t("جارٍ البحث عن الألعاب المثبتة…", "Looking for installed games…")
    : !games.length ? t("لم نجد ألعاباً مثبتة. اختر مجلد اللعبة بنفسك.", "No installed games were found. Choose the game folder yourself.")
    : !shown.length ? t("لا توجد لعبة بهذا الاسم.", "No game has that name.") : "";
  rebuild($("games"), ...shown.map((game) => {
    const open = view.title && view.game_dir === game.path;
    const node = h("button", { type: "button", className: "game", onclick: () => openGame(game.path), ariaCurrent: open ? "true" : null },
      h("b", { dir: "auto", textContent: game.title }),
      h("small", {}, ltr(game.store), open && t("، مفتوحة الآن", ", open now")),
      h("bdi", { className: "path", dir: "ltr", textContent: game.path }));
    return h("li", {}, node);
  }));
}

/** Types the user left out of translation stay in English inside the game. */
function keptEnglish() {
  const names = view.types.filter((type) => !type.selected).map((type) => t(...TYPES[type.id]));
  return names.length ? t(`تبقى بالإنجليزية: ${listed(names)}.`, `Stays in English: ${listed(names)}.`) : "";
}

function renderText() {
  const { scan, status, settings } = view;
  if (!view.title) return;
  $("scan-engine").textContent = scan ? [scan.engine, scan.detail].filter(Boolean).join(" ") : "";
  $("scan-root").textContent = scan?.root ?? view.game_dir;
  $("no-scan").hidden = Boolean(scan) || busy;
  const extracted = status.total > 0;
  $("text-block").hidden = !scan && !extracted;
  $("text-state").textContent = extracted
    ? t(`استُخرج ${count(status.total, "line")}. المترجم ${number(status.passed)}، وللمراجعة ${number(status.review)}.`, `${count(status.total, "line")} extracted: ${number(status.passed)} translated, ${number(status.review)} to review.`)
    : t("لم تُستخرج النصوص بعد. اختر لغة الأصل ثم استخرجها.", "Nothing extracted yet. Choose the source language, then extract.");
  $("import").hidden = $("import-note").hidden = !extracted;
  $("home-meter").hidden = !extracted;
  $("extract").textContent = extracted ? t("إعادة استخراج النصوص", "Extract the text again") : t("استخراج النصوص", "Extract the text");
  $("extract").classList.toggle("primary", !extracted);
  $("language-field").hidden = $("extract").hidden = $("auto-setup").hidden = $("lang-files").hidden = $("target-note").hidden = !scan;
  const skipped = view.skipped ?? [];
  $("skipped").hidden = !skipped.length;
  $("skipped-title").textContent = t(`ملفات لم نستطع قراءتها (${number(skipped.length)})، فالنص ناقص`, `Files that could not be read (${number(skipped.length)}), so text is missing`);
  $("skipped-list").replaceChildren(...skipped.map((line) => h("li", { textContent: line })));
  if (!scan) return;
  const select = $("source-language");
  const chosen = select.dataset.root === scan.root && scan.languages.some((l) => l.code === select.value) ? select.value : settings.source_lang;
  select.dataset.root = scan.root;
  select.replaceChildren(...scan.languages.map((language) => option(language.code, language.code)));
  select.value = chosen;
  renderFiles();
  const shipped = scan.languages.some((l) => l.code === settings.target_lang);
  $("target-note").replaceChildren(
    shipped ? t("ستظهر العربية في اللعبة مكان اللغة ", "Arabic will replace this language in the game: ") : t("ستُضاف العربية إلى اللعبة كلغة جديدة بالرمز ", "Arabic will be added to the game as a new language: "),
    ltr(settings.target_lang),
    t(". يمكنك تغيير ذلك في خطوة النشر. ", ". You can change this on the Publish step. "),
    keptEnglish(),
  );
}

/** Some games have thousands of files; the list is built only while it is open. */
function renderFiles() {
  const language = view.scan?.languages.find((l) => l.code === $("source-language").value);
  const files = $("lang-files").open && language ? language.files : [];
  $("file-paths").replaceChildren(...files.map((file) => h("li", { textContent: file })));
}

/* ---------- step 2: characters and dialects ---------- */

const GENDERS = { unknown: ["غير معروف", "Unknown"], male: ["ذكر", "Male"], female: ["أنثى", "Female"], non_binary: ["غير ذلك", "Non-binary"] };
const SOURCES = { user: ["أضفته أنت", "added by you"], fandom: ["من الويكي", "from the wiki"], model: ["استنتجه النموذج", "inferred by the model"], text: ["من نص اللعبة", "from the game's text"] };
const sourceName = (source) => (SOURCES[source] ? t(...SOURCES[source]) : source);
const knownCharacter = (name) => view.knowledge.characters.find((c) => c.name === name);
/** Edits start from the latest saved sheet, so two quick edits do not undo each other. */
const confirmCharacter = (name, edit) => change("confirm_character", { character: { ...(knownCharacter(name) ?? { name, source: "user" }), ...edit } });
const saveNotes = () => change("save_notes", { notes: $("notes").value, glossary: $("glossary").value, wikiAddress: $("wiki-address").value });
const dialogueOf = (name) => Math.max(knownCharacter(name)?.dialogue_lines ?? 0, view.characters[name] ?? 0);

function renderCast() {
  const { knowledge, settings, status } = view;
  const { characters, places, wiki } = knowledge;
  const has = status.total > 0;
  $("cast-empty").hidden = has;
  $("cast-body").hidden = !has;
  const searched = Boolean(wiki || places.length || characters.some((c) => c.source !== "text"));
  const asking = askWiki ?? view.wiki_missing;
  $("discover").hidden = !has || asking;
  $("discover").textContent = searched ? t("البحث عن الشخصيات من جديد", "Search for characters again") : t("تعرّف على الشخصيات", "Find the characters");
  $("discover").classList.toggle("primary", !searched);
  $("know-warning").hidden = !view.warning;
  $("know-warning").textContent = view.warning
    ? `${view.warning}. ${t("تأكد من نموذج الترجمة ثم ابحث من جديد، أو أكمل بما عندك.", "Check the translation model and search again, or go on with what was found.")}`
    : "";
  renderAgentLive();

  $("wiki-ask").hidden = !asking;
  fill($("wiki-address"), knowledge.wiki_address);
  $("wiki-ask-note").textContent = view.wiki_missing
    ? knowledge.wiki_address
      ? t("لم نجد شخصيات في هذا الرابط. تأكد أنه رابط ويكي اللعبة نفسها.", "No characters were found at this link. Check that it is this game's own wiki.")
      : t("لم نجد ويكي لهذه اللعبة. إذا كنت تعرف واحداً على Fandom أو wiki.gg أو غيرهما فالصق رابطه هنا.", "No wiki was found for this game. If you know one on Fandom, wiki.gg or elsewhere, paste its link here.")
    : t("الصق رابط أي صفحة من الويكي الصحيح.", "Paste the link of any page in the right wiki.");

  $("tab-cast-count").textContent = number(Object.keys(view.characters).length);
  all("#cast-tabs [role=tab]").forEach((node) => (node.ariaSelected = String(node.dataset.tab === castTab)));
  all("#cast-body .tab").forEach((node) => (node.hidden = node.id !== `tab-${castTab}`));
  renderPeople();
  renderAssignments();
  renderLibrary();

  $("online").checked = view.prefs.online && Boolean(settings.title);
  $("online-note").replaceChildren(...(settings.title
    ? [t("في Fandom وWikipedia. يُرسل اسم اللعبة فقط: ", "On Fandom and Wikipedia. Only the game's name is sent: "), h("bdi", { textContent: settings.title })]
    : [t("غير متاح لملف منفصل بدون لعبة.", "Not available for a loose file without a game.")]));
  $("wiki").hidden = !wiki;
  if (wiki) {
    $("open-wiki").textContent = wiki.title;
    $("open-wiki").title = wiki.url;
    $("wiki-provider").replaceChildren(ltr(wiki.provider), t("، يفتح في المتصفح", ", opens in your browser"));
    $("other-wiki").hidden = asking;
    $("wiki-summary").textContent = wiki.summary;
  }
  $("places").hidden = !places.length;
  $("places-title").textContent = t(`أماكن وأسماء أخرى (${number(places.length)})`, `Places and other names (${number(places.length)})`);
  $("place-list").replaceChildren(...places.map((place) => h("li", {},
    h("b", { dir: "auto", textContent: place.name }),
    h("small", { textContent: sourceName(place.source) }),
    place.summary && h("small", { dir: "auto", textContent: place.summary }))));
  fill($("notes"), knowledge.notes);
  fill($("glossary"), knowledge.glossary);
}

/** Names matching the roster's search and filter, the most talkative first. */
function castNames() {
  const filter = $("cast-filter").value;
  const query = $("cast-search").value.trim().toLowerCase();
  const names = Object.keys(view.characters).sort((a, b) =>
    dialogueOf(b) - dialogueOf(a) || (knownCharacter(b)?.mentions ?? 0) - (knownCharacter(a)?.mentions ?? 0) || a.localeCompare(b));
  const anyoneSpeaks = names.some((name) => dialogueOf(name) > 0);
  return names.filter((name) => {
    const c = knownCharacter(name);
    if (filter === "speaking" && anyoneSpeaks && !dialogueOf(name)) return false;
    if (filter === "custom" && !c?.accent) return false;
    if (filter === "ask" && !view.unclear.includes(name)) return false;
    return !query || [name, c?.arabic_name, c?.role, c?.bio, c?.place, ...(c?.groups ?? [])].filter(Boolean).join(" ").toLowerCase().includes(query);
  });
}

function renderPeople() {
  const names = castNames();
  // Keep the open sheet unless its character is gone or filtered away.
  if (!names.includes(picked)) picked = names[0] ?? "";
  const unclear = view.unclear.length;
  const ask = unclear && $("cast-filter").value !== "ask"
    ? h("li", {}, button(t(`${count(unclear, "character")}: الجنس غير معروف. حدده ليُترجم الكلام صحيحاً.`, `${count(unclear, "character")} of unknown gender. Set it so their speech is translated right.`),
      () => { $("cast-filter").value = "ask"; renderPeople(); }, { className: "notice" }))
    : null;
  const rows = names.map((name) => {
    const c = knownCharacter(name);
    const lines = dialogueOf(name);
    const node = h("button", { type: "button", ariaCurrent: name === picked ? "true" : null, onclick: () => pick(name) },
      h("b", { dir: "auto", textContent: name }),
      h("small", { textContent: listed([c?.arabic_name && iso(c.arabic_name), lines ? count(lines, "line") : t("بدون حوار", "no dialogue"), view.unclear.includes(name) && t("الجنس؟", "gender?")]) }),
      tag(effectiveAccent(c, view.prefs.accent_assignments).id));
    node.dataset.name = name;
    return h("li", {}, node);
  });
  const empty = !Object.keys(view.characters).length
    ? t("لا توجد شخصيات بعد. اضغط «تعرّف على الشخصيات» أو أضف واحدة بالأسفل.", "No characters yet. Press Find the characters, or add one below.")
    : t("لا توجد شخصيات مطابقة. غيّر البحث أو اختر «الكل».", "No matching characters. Change the search or choose Everyone.");
  rebuild($("people"), ask, ...(rows.length ? rows : [h("li", {}, h("p", { className: "quiet", textContent: empty }))]));
  renderPerson();
}

function pick(name) {
  picked = name;
  all("#people button[data-name]").forEach((node) => (node.ariaCurrent = node.dataset.name === name ? "true" : null));
  renderPerson();
  if (window.innerWidth <= 760) $("person").scrollIntoView();
}

function renderPerson() {
  const box = $("person");
  if (!picked) {
    box.replaceChildren(h("p", { className: "quiet", textContent: t("اختر شخصية من القائمة لترى سلوكها ولهجتها وأمثلة من كلامها.", "Pick a character to see how they behave, their dialect and what they say.") }));
    return;
  }
  const name = picked;
  const c = knownCharacter(name) ?? { name, gender: "unknown", aliases: [], groups: [], samples: [] };
  const assigned = view.prefs.accent_assignments;
  const voice = effectiveAccent(c, assigned);
  const accent = view.accents.find((a) => a.id === voice.id);
  const groups = (c.groups ?? []).map((g) => g.trim()).filter(Boolean);
  const place = (c.place ?? "").trim().toLowerCase();
  const setVoice = (edit) => change("set_voice", { name, accent: c.accent ?? "", groups: groups.join(", "), place, ...edit });
  const label = (ar, en) => `${t(ar, en)}: ${name}`;
  const field = (key, ar, en, node, wide) => h("label", { className: wide ? "wide" : "" }, h("span", {}, t(ar, en), originBadge(c, key)),
    Object.assign(node, { value: c[key] ?? "", ariaLabel: label(ar, en), onchange: (e) => confirmCharacter(name, { [key]: e.target.value.trim() }) }));

  const gender = h("select", {}, ...Object.entries(GENDERS).map(([value, names]) => option(value, t(...names))));
  const groupsMap = assigned.group_accent_ids ?? {};
  const otherGroups = [...new Set([...view.knowledge.characters.flatMap((x) => x.groups ?? []), ...Object.keys(groupsMap)].map((g) => g.trim().toLowerCase()))]
    .filter((g) => g && !groups.some((own) => own.toLowerCase() === g)).sort();
  const addGroup = h("select", { ariaLabel: label("إضافة مجموعة", "Add group"), onchange: (e) => e.target.value && setVoice({ groups: [...groups, e.target.value].join(", ") }) },
    option("", t("+ إضافة إلى مجموعة…", "+ Add to group…")),
    ...otherGroups.map((g) => option(g, groupsMap[g] ? `${g} (${accentName(groupsMap[g])})` : g)));
  const places = [...new Set([...view.knowledge.places.map((p) => p.name), ...view.knowledge.characters.map((x) => x.place ?? ""), ...Object.keys(assigned.place_accent_ids ?? {}), place]
    .map((p) => p.trim().toLowerCase()).filter(Boolean))].sort();
  const placeSelect = h("select", { ariaLabel: label("المكان", "Place"), onchange: (e) => setVoice({ place: e.target.value }) },
    option("", t("بدون مكان", "No place")),
    ...places.map((p) => option(p, assigned.place_accent_ids?.[p] ? `${p} (${accentName(assigned.place_accent_ids[p])})` : p)));
  placeSelect.value = place;

  const dialect = fillAccents(h("select", { ariaLabel: label("اللهجة", "Dialect"), onchange: (e) => setVoice({ accent: e.target.value }) }),
    c.accent ?? "", t("تلقائي (من المجموعة أو المكان أو اللعبة)", "Automatic (group, place or game)"));
  const voiceBox = toned(h("div", { className: "voice-box" },
    h("div", { className: "row" },
      h("label", {}, h("span", { textContent: t("اللهجة التي يتكلم بها", "The dialect they speak") }), dialect),
      button(t("أعد ترجمة سطوره بهذه اللهجة", "Translate their lines again in this dialect"), () => retranslate(name),
        { disabled: busy || view.status.running || !dialogueOf(name) })),
    h("small", { textContent: `${t("الآن", "Now")}: ${accentName(voice.id)}${t("، ", ", ")}${voice.from}` }),
    accent?.examples[0] && h("q", { lang: "ar", dir: "rtl", textContent: accent.examples[0].target })), voice.id);

  const said = h("div", { id: "said" });
  rebuild(box,
    h("h2", {}, h("bdi", { textContent: name }), c.arabic_name && h("small", {}, h("bdi", { textContent: c.arabic_name }))),
    h("p", { className: "quiet", textContent: listed([c.source && sourceName(c.source), c.mentions && t(`يُذكر ${count(c.mentions, "time")}`, `mentioned ${count(c.mentions, "time")}`), c.aliases?.length && listed(c.aliases.map(iso))]) }),
    view.unclear.includes(name) && h("div", { className: "notice row" },
      h("span", { textContent: t("الجنس غير معروف:", "Gender unknown:") }),
      ...["male", "female"].map((value) => button(t(...GENDERS[value]), () => confirmCharacter(name, { gender: value }))),
      button(t("ليس شخصية", "Not a character"), () => dismiss(name))),
    voiceBox,
    h("h3", { textContent: t("السلوك والشخصية", "Behaviour and personality") }),
    h("div", { className: "profile" },
      field("bio", "كيف يتصرف ويتكلم (يقرؤه المترجم)", "How they act and talk (the translator reads this)", h("textarea", { dir: "auto", rows: 3 }), true),
      field("arabic_name", "الاسم بالعربية", "Arabic name", h("input", { dir: "auto" })),
      field("gender", "الجنس", "Gender", gender),
      field("role", "الدور", "Role", h("input", { dir: "auto" }))),
    (c.wiki?.length || c.wiki_url) && h("h3", { textContent: t("من الويكي", "From the wiki") }),
    c.wiki?.length > 0 && h("dl", { className: "facts" }, ...c.wiki.flatMap((fact) => [h("dt", { dir: "auto", textContent: fact.label }), h("dd", { dir: "auto", textContent: fact.value })])),
    c.wiki_url && h("p", { className: "row" },
      button(t("افتح صفحة الشخصية في المتصفح", "Open the character's page in the browser"), () => quietly("open_character_wiki", { name }), { id: "character-wiki" }),
      h("bdi", { className: "path", dir: "ltr", textContent: c.wiki_url })),
    h("h3", {}, t("المجموعات والمكان", "Groups and place"), originBadge(c, "groups")),
    h("div", { className: "chips" },
      ...groups.map((g) => button(`${g} ×`, () => setVoice({ groups: groups.filter((x) => x !== g).join(", ") }),
        { dir: "auto", ariaLabel: `${t("إزالة من المجموعة", "Remove from group")}: ${g}` })),
      addGroup),
    h("div", { className: "row" }, placeSelect),
    h("h3", { textContent: t("من كلامه", "What they say") }),
    said,
    h("div", { className: "row" },
      button(t("عرض كل سطوره", "Show all their lines"), () => showLinesOf(name), { disabled: !view.characters[name] }),
      button(t("ليس شخصية", "Not a character"), () => dismiss(name), { className: "danger" })));
  loadSaid(name, c, said);
}

async function loadSaid(name, character, box) {
  const samples = () => (character.samples ?? []).map((source) => ({ source, translation: "" }));
  let lines = [];
  try {
    if (view.characters[name]) {
      const result = await invoke("rows", { filter: "all", search: "", speaker: name, page: 0, after: null });
      lines = result.rows.slice(0, 5).map((row) => row.entry);
    }
  } catch {
    // The samples below are enough; the lines table reports its own errors.
  }
  if (!lines.length) lines = samples();
  box.replaceChildren(...(lines.length ? lines.map((line) => h("div", { className: "said" },
    h("p", { dir: "auto", textContent: line.source }),
    h("p", { dir: "rtl", lang: "ar", textContent: line.translation || "" , className: line.translation ? "" : "quiet" }, !line.translation && t("لم يُترجم بعد", "Not translated yet"))))
    : [h("p", { className: "quiet", textContent: t("لا يوجد له كلام في النص.", "No dialogue of theirs in the text.") })]));
}

async function dismiss(name) {
  if (!(await ask(t(`حذف ${iso(name)} من الشخصيات؟ لن يعود عند البحث من جديد.`, `Remove ${name} from the characters? A new search will not bring it back.`), t("ليس شخصية", "Not a character")))) return;
  change("dismiss_character", { name });
}

async function retranslate(name) {
  if (!view.prefs.model) return go("model");
  const voice = effectiveAccent(knownCharacter(name), view.prefs.accent_assignments);
  let total;
  try {
    ({ total } = await invoke("rows", { filter: "all", search: "", speaker: name, page: 0, after: null }));
  } catch (error) {
    return showError(t("تعذرت قراءة السطور", "The lines could not be read"), String(error));
  }
  const text = t(
    `سطور ${iso(name)}: ${number(total)}. ستُعاد ترجمة المحدد منها بلهجة «${accentName(voice.id)}»، بما فيها ما عدّلته بيدك. تبقى الترجمة الحالية حتى تحل محلها الجديدة.`,
    `${name} has ${count(total, "line")}. The selected ones will be translated again in “${accentName(voice.id)}”, including ones you edited. The current text stays until the new one replaces it.`);
  if (!(await ask(text, t("أعد الترجمة", "Translate again")))) return;
  run(t("جارٍ بدء الترجمة…", "Starting the translation…"), t("تعذر بدء الترجمة", "Translation could not start"), async () => {
    reportClosed = false;
    const lines = await invoke("retranslate_speaker", { name });
    await invoke("start_translation", { review: false, speaker: name });
    say(t(`بدأت ترجمة ${count(lines, "line", true)} لـ${iso(name)}.`, `Translating ${count(lines, "line")} of ${name}.`));
  });
}

function showLinesOf(name) {
  $("search").value = "";
  Object.assign(review, { filter: "all", speaker: name, page: 0 });
  go("review");
}

/** Group and place dialects, from what was found and what the user added. */
function renderAssignments() {
  const assigned = view.prefs.accent_assignments;
  const query = $("group-search").value.trim().toLowerCase();
  const inherited = t(`لهجة اللعبة (${accentName(assigned.default_accent_id)})`, `Game dialect (${accentName(assigned.default_accent_id)})`);

  const assignments = (key, items, listId, summaryId, none) => {
    const map = assigned[key] ?? {};
    const sorted = [...items.values()].sort((a, b) => Boolean(map[b.key]) - Boolean(map[a.key]) || b.members.length - a.members.length || a.name.localeCompare(b.name));
    $(summaryId).textContent = sorted.length ? t(`لها لهجة: ${number(sorted.filter((i) => map[i.key]).length)} من ${number(sorted.length)}`, `With a dialect: ${number(sorted.filter((i) => map[i.key]).length)} of ${number(sorted.length)}`) : "";
    const set = (item, id) => {
      const next = { ...map };
      if (id) next[item] = id;
      else delete next[item];
      saveAssignments({ [key]: next });
    };
    const visible = sorted.filter((i) => !query || [i.name, i.summary, ...i.members].join(" ").toLowerCase().includes(query));
    rebuild($(listId), ...(visible.length ? visible.map((item) => toned(h("li", {},
      h("div", {}, h("b", { dir: "auto", textContent: item.name }),
        h("small", { dir: "auto", textContent: item.members.length ? listed(item.members.slice(0, 6)) + (item.members.length > 6 ? ` +${item.members.length - 6}` : "") : item.summary })),
      fillAccents(h("select", { ariaLabel: item.name, onchange: (e) => set(item.key, e.target.value) }), map[item.key] ?? "", inherited),
      map[item.key] && button("×", () => set(item.key, ""), { title: t("إلغاء التخصيص", "Clear"), ariaLabel: `${t("إلغاء التخصيص", "Clear")}: ${item.name}` })), map[item.key]))
      : [h("p", { className: "quiet", textContent: sorted.length ? t("لا نتائج للبحث.", "Nothing matches.") : none })]));
  };

  const collect = () => new Map();
  const add = (map, name, extra = {}) => {
    const key = name.trim().toLowerCase();
    if (!key) return null;
    if (!map.has(key)) map.set(key, { key, name: name.trim(), summary: "", members: [], ...extra });
    return map.get(key);
  };
  const groups = collect();
  const places = collect();
  for (const p of view.knowledge.places) add(places, p.name, { summary: p.summary || "" });
  for (const c of view.knowledge.characters) {
    for (const g of c.groups ?? []) add(groups, g)?.members.push(c.name);
    add(places, c.place ?? "")?.members.push(c.name);
  }
  Object.keys(assigned.group_accent_ids ?? {}).forEach((g) => add(groups, g));
  Object.keys(assigned.place_accent_ids ?? {}).forEach((p) => add(places, p));
  assignments("group_accent_ids", groups, "groups-grid", "groups-summary", t("لا توجد مجموعات بعد. ابحث عن الشخصيات أو أضف مجموعة بالأسفل.", "No groups yet. Find the characters, or add a group below."));
  assignments("place_accent_ids", places, "places-grid", "places-summary", t("لا توجد أماكن بعد. ابحث عن الشخصيات أو أضف مكاناً بالأسفل.", "No places yet. Find the characters, or add a place below."));
  for (const id of ["group-accent", "place-accent"]) fillAccents($(id), $(id).value || view.accents[0]?.id);
}

/** The dialect being read in the library, and whether its form is open. */
let shownAccent = "";
let editingAccent = false;

function renderLibrary() {
  const assigned = view.prefs.accent_assignments;
  $("dialect-priority").value = priorityList(assigned).join(",");
  if (!view.accents.some((a) => a.id === shownAccent)) {
    shownAccent = assigned.default_accent_id ?? view.accents[0]?.id ?? "";
    editingAccent = false;
  }
  rebuild($("accents"), ...view.accents.map((accent) => h("li", {}, toned(h("button", { type: "button", ariaCurrent: accent.id === shownAccent ? "true" : null, onclick: () => showAccent(accent.id) },
    h("b", { dir: "auto", textContent: accentName(accent.id) }),
    h("small", { textContent: listed([accent.id === assigned.default_accent_id && t("لهجة اللعبة", "game dialect"), view.custom_accents?.includes(accent.id) && t("معدّلة", "edited")]) })), accent.id))));
  $("accent-folder").textContent = view.accent_folder;
  // An open form keeps what is being typed; it is rebuilt only when closed or switched.
  if (!editingAccent) renderAccent();
}

function showAccent(id) {
  shownAccent = id;
  editingAccent = false;
  renderLibrary();
  sync();
}

/** One entry per line, fields separated by |. */
const LISTS = [
  ["grammar", "قواعد اللهجة", "Grammar rules"],
  ["markers", "كلمات تدل على هذه اللهجة", "Words that mark this dialect"],
  ["forbidden", "كلمات ممنوعة (فصحى أو لهجة أخرى)", "Forbidden words (standard Arabic or another dialect)"],
  ["preferred_phrases", "عبارات مفضّلة", "Preferred phrases"],
  ["avoid_phrases", "عبارات يتجنبها", "Phrases to avoid"],
];
const NOTES = { reference: ["من ترجمتك المرجعية", "from your reference translation"], written: ["مكتوب للمكتبة", "written for the library"] };

function renderAccent() {
  const box = $("accent-detail");
  const accent = view.accents.find((a) => a.id === shownAccent);
  if (!accent) return box.replaceChildren();
  const isDefault = accent.id === view.prefs.accent_assignments.default_accent_id;
  const custom = view.custom_accents?.includes(accent.id);
  const section = (ar, en, ...nodes) => (nodes.length ? [h("h3", { textContent: t(ar, en) }), ...nodes] : []);
  const arabic = (tag, text) => h(tag, { dir: "auto", textContent: text });
  const lexicon = accent.lexicon ?? [];
  rebuild(box,
    h("h2", { dir: "auto", textContent: accentName(accent.id) }),
    h("p", { dir: "auto", className: "quiet", textContent: accent.summary }),
    h("div", { className: "row" },
      button(isDefault ? t("هذه لهجة اللعبة الافتراضية", "This is the game's default dialect") : t("اجعلها لهجة اللعبة", "Make it the game's dialect"),
        () => saveAssignments({ default_accent_id: accent.id }), { disabled: busy || isDefault, id: "accent-default" }),
      button(t("تعديل", "Edit"), () => editAccent(accent), { id: "accent-edit" }),
      custom && button(t("الرجوع للأصل", "Restore the original"), () => resetAccent(accent.id), { id: "accent-reset", className: "danger" })),
    ...section("طريقة الكلام", "How to write it", ...(accent.system_guidance ? [arabic("p", accent.system_guidance)] : [])),
    ...LISTS.flatMap(([key, ar, en]) => {
      const items = accent[key] ?? [];
      return items.length ? section(ar, en, h("ul", { className: "rules" }, ...items.map((item) => arabic("li", item)))) : [];
    }),
    ...(lexicon.length ? section("القاموس", "Lexicon", h("div", { className: "table", tabIndex: 0 }, h("table", {},
      h("tr", {}, h("th", { textContent: "English" }), h("th", { textContent: t("الفصحى", "Standard Arabic") }), h("th", { textContent: t("في هذه اللهجة", "In this dialect") })),
      ...lexicon.map((word) => h("tr", {}, h("td", {}, ltr(word.en)), arabic("td", word.msa), arabic("td", word.to)))))) : []),
    ...(accent.examples.length ? section("أمثلة", "Examples", ...accent.examples.map((example) => h("div", { className: "example" },
      h("p", { dir: "auto", textContent: example.source }),
      h("p", { dir: "rtl", lang: "ar", textContent: example.target }),
      example.note && h("span", { className: "badge", textContent: NOTES[example.note] ? t(...NOTES[example.note]) : example.note })))) : []));
}

function editAccent(accent) {
  editingAccent = true;
  const lines = (items) => items.join("\n");
  const area = (id, ar, en, value, rows = 4) => h("label", {}, h("span", { textContent: t(ar, en) }), h("textarea", { id: `edit-${id}`, dir: "auto", rows, value: value ?? "" }));
  const form = h("form", { onsubmit: (e) => { e.preventDefault(); saveAccent(accent); } },
    h("h2", { textContent: t(`تعديل ${iso(accentName(accent.id))}`, `Edit ${accentName(accent.id)}`) }),
    h("p", { className: "quiet", textContent: t("سطر لكل بند. يحفظ التعديل في ملف خاص بك ويبقى الأصل كما هو.", "One entry per line. Changes are saved to your own file; the original stays as it is.") }),
    area("summary", "وصف مختصر", "Short description", accent.summary, 2),
    area("system_guidance", "طريقة الكلام", "How to write it", accent.system_guidance),
    ...LISTS.map(([key, ar, en]) => area(key, ar, en, lines(accent[key] ?? []))),
    area("lexicon", "القاموس: الإنجليزية | الفصحى | اللهجة", "Lexicon: English | standard Arabic | dialect", lines((accent.lexicon ?? []).map((w) => `${w.en} | ${w.msa} | ${w.to}`)), 8),
    area("examples", "أمثلة: الأصل | الترجمة | مصدرها (اختياري)", "Examples: source | translation | origin (optional)", lines(accent.examples.map((x) => [x.source, x.target, x.note].filter(Boolean).join(" | "))), 8),
    h("div", { className: "row" }, h("button", { className: "primary", id: "accent-save", textContent: t("حفظ", "Save") }),
      button(t("إلغاء", "Cancel"), () => showAccent(accent.id), { id: "accent-cancel" })));
  $("accent-detail").replaceChildren(form);
  $("edit-summary").focus();
}

/** The form back as a dialect, or the first line that has the wrong number of fields. */
function readAccent(accent) {
  const lines = (key) => $(`edit-${key}`).value.split("\n").map((s) => s.trim()).filter(Boolean);
  const fields = (line) => line.split("|").map((s) => s.trim());
  const bad = lines("lexicon").find((l) => fields(l).length !== 3 || !fields(l)[2]) ?? lines("examples").find((l) => ![2, 3].includes(fields(l).length));
  if (bad) return { bad };
  return { accent: {
    ...accent,
    summary: $("edit-summary").value.trim(),
    system_guidance: $("edit-system_guidance").value.trim(),
    ...Object.fromEntries(LISTS.map(([key]) => [key, lines(key)])),
    lexicon: lines("lexicon").map((l) => { const [en, msa, to] = fields(l); return { en, msa, to }; }),
    examples: lines("examples").map((l) => { const [source, target, note] = fields(l); return { source, target, note: note || null }; }),
  } };
}

async function saveAccent(original) {
  const { accent, bad } = readAccent(original);
  if (bad) return showError(t("سطر غير مكتمل", "A line is incomplete"), bad);
  try {
    view = await invoke("save_accent", { accent });
  } catch (error) {
    return showError(t("تعذر حفظ اللهجة", "The dialect could not be saved"), String(error));
  }
  editingAccent = false;
  render();
  say(t("حُفظت اللهجة. تُطبّق على ما يُترجم من الآن.", "Dialect saved. It applies to what is translated from now on."));
}

async function resetAccent(id) {
  if (!(await ask(t("حذف تعديلاتك على هذه اللهجة والرجوع للأصل؟ اللهجة التي أضفتها أنت ولا أصل لها تُحذف كلها.", "Delete your changes to this dialect and restore the original? A dialect you added yourself, with no original, is removed altogether."), t("الرجوع للأصل", "Restore")))) return;
  editingAccent = false;
  change("reset_accent", { id });
}

/** Where a sheet's field came from, so a guess is never mistaken for a fact. */
function originBadge(character, field) {
  const from = character.confirmed ? "user" : character.origin?.[field];
  const names = { wiki: ["من الويكي", "wiki"], text: ["من نص اللعبة", "game text"], model: ["تخمين النموذج", "model's guess"], user: ["من اختيارك", "yours"] };
  const value = character[field];
  const empty = !value?.length || value === "unknown";
  return !empty && names[from] && h("span", { className: `badge ${from === "model" ? "guess" : ""}`, textContent: t(...names[from]) });
}

function renderAgentLive() {
  const steps = view.status.agent_steps ?? [];
  const thoughts = view.status.agent_thoughts ?? [];
  const panel = $("agent-live");
  panel.hidden = !steps.length && !thoughts.length;
  const active = Boolean(view.status.discovering);
  if (active) panel.open = true;
  $("agent-live-title").textContent = active
    ? t("البرنامج يتعرّف على الشخصيات…", "Finding the characters…")
    : steps.some((s) => s.status === "failed")
      ? t("توقف البحث قبل أن يكتمل", "The search stopped before finishing")
      : t("خطوات البحث الأخير", "Steps of the last search");
  $("agent-steps").replaceChildren(...steps.map((s) => h("li", { className: s.status, title: s.detail },
    `${s.status === "done" ? "✓ " : ""}${view.prefs.english ? s.title_en : s.title_ar}`)));
  $("agent-thoughts").replaceChildren(...thoughts.map((line) => h("li", { dir: "auto", textContent: line })));
  $("agent-thoughts").scrollTop = $("agent-thoughts").scrollHeight;
}

/* ---------- publish and model ---------- */

function renderPack() {
  const { scan, settings } = view;
  const form = $("pack-form");
  $("pack-empty").hidden = Boolean(view.title);
  form.hidden = !view.title;
  $("catalog-url").value ||= view.prefs.catalog_url;
  if (!view.title) return;
  form.querySelector("[value=project]").disabled = !scan;
  const source = scan && packFrom !== "files" ? "project" : "files";
  form.querySelector(`[value=${source}]`).checked = true;
  $("pack-files").hidden = source !== "files";
  $("file-list").replaceChildren(...view.pack_files.map((path) => h("li", { textContent: path })));
  $("originals-line").hidden = !view.originals_dir;
  $("originals-path").textContent = view.originals_dir ?? "";
  $("no-font-note").hidden = !(scan && !scan.fonts && /unity|godot/i.test(scan.engine));
  for (const name of ["title", "locale", "release", "shape_width"]) fill(form.elements[name], settings[name]);
  $("install-options").hidden = source !== "project";
  if (scan) {
    const shipped = scan.languages.map((l) => l.code);
    const added = scan.new_language ? [...new Set([scan.target, settings.target_lang, "ar"])].filter((code) => code && !shipped.includes(code)) : [];
    form.elements.target_lang.replaceChildren(
      ...added.map((code) => option(code, t(`لغة جديدة: ${code}`, `New language: ${code}`))),
      ...shipped.map((code) => option(code, t(`مكان ${code}`, `Replace ${code}`))));
    form.elements.target_lang.value = settings.target_lang;
    $("slot-note").textContent = scan.new_language ? "" : t("هذه اللعبة لا تقبل لغة جديدة، فتحل الترجمة مكان إحدى لغاتها.", "This game accepts no new language, so the translation replaces one of its own.");
    form.elements.shape.checked = settings.shape;
    $("width-field").hidden = !settings.shape;
    form.elements.replace_font.checked = settings.replace_font;
    $("font-field").hidden = !scan.fonts;
  }
  fill($("catalog-url"), view.prefs.catalog_url);
  $("token-note").textContent = view.catalog_token_saved ? t("يوجد رمز محفوظ لهذا العنوان. اترك الخانة فارغة لاستخدامه.", "A token is saved for this address. Leave this empty to use it.") : "";
}

function renderModel() {
  fill($("model-url"), view.prefs.model_url);
  fill($("model"), view.prefs.model);
  fill($("workers"), String(view.prefs.workers || 3));
  const url = (view.prefs.model_url || "").toLowerCase();
  const preset = url.includes("generativelanguage.googleapis.com")
    ? (view.prefs.model.toLowerCase().includes("pro") ? "gemini-pro" : "gemini-flash")
    : url.includes("openrouter.ai") ? "openrouter"
    : url.includes("127.0.0.1") || url.includes("localhost") ? "lm-studio" : "";
  all("#provider-presets button").forEach((node) => {
    node.classList.toggle("primary", node.dataset.preset === preset);
    node.ariaPressed = String(node.dataset.preset === preset);
  });
  $("key-note").textContent = view.model_key_saved
    ? t("يوجد مفتاح محفوظ لهذا العنوان في مخزن بيانات الاعتماد في ويندوز.", "A key for this address is saved in Windows Credential Manager.")
    : t("لا يوجد مفتاح محفوظ لهذا العنوان.", "No key is saved for this address.");
  $("key-delete").hidden = !view.model_key_saved;
  $("model-done").hidden = !(view.prefs.model && view.status.total);
  rebuild($("models"), ...models.map((id) => h("label", { className: "check" },
    h("input", { type: "radio", name: "model-choice", value: id, checked: id === view.prefs.model, onchange: () => savePrefs({ model: id }) }),
    ltr(id))));
}

/* ---------- status ---------- */

function renderLog() {
  const text = view.status.log.join("\n");
  for (const id of ["log", "know-log"]) {
    $(id).hidden = !text;
    $(id).querySelector("pre").textContent = text;
  }
}

/** The one thing to do next, or nothing while work is running. */
function nextStep() {
  const { status, scan, title, knowledge, unclear, prefs, file_mode } = view;
  if (busy || status.running || status.discovering) return null;
  if (!status.total) {
    if (!title) return current === "home" ? null : [t("ابدأ باختيار لعبة.", "Start by choosing a game."), t("اختيار لعبة", "Choose a game"), () => go("home")];
    return scan ? [t("الخطوة التالية: استخراج نصوص اللعبة.", "Next: extract the game's text."), t("استخراج النصوص", "Extract the text"), () => { go("home"); extract(); }] : null;
  }
  if (!prefs.model) return [t("الخطوة التالية: اختيار نموذج الترجمة.", "Next: choose the translation model."), t("إعداد النموذج", "Set up the model"), () => go("model")];
  if (!knowledge.characters.length && !file_mode) return [t("الخطوة التالية: التعرّف على الشخصيات وسلوكها.", "Next: find the characters and how they behave."), t("تعرّف على الشخصيات", "Find the characters"), () => { go("cast"); discover(); }];
  if (unclear.length && !status.passed) return [t(`قبل الترجمة: ${count(unclear.length, "character")} جنسها غير معروف.`, `Before translating: ${count(unclear.length, "character")} of unknown gender.`), t("حدد الجنس", "Set the gender"),
    () => { castTab = "cast"; $("cast-filter").value = "ask"; go("cast"); }];
  if (status.waiting) return current === "review" ? null : [t(`${count(status.waiting, "line")} تنتظر الترجمة.`, `${count(status.waiting, "line")} waiting to be translated.`), t("ابدأ الترجمة", "Start translating"), () => { go("review"); translateLines(false); }];
  if (status.review) return [t(`${count(status.review, "line")} تحتاج مراجعتك.`, `${count(status.review, "line")} need your review.`), t("راجعها", "Review them"),
    () => { current = "review"; review.speaker = ""; $("search").value = ""; render(); setFilter("review", "next"); }];
  if (status.passed && !file_mode && current !== "pack") return [t("الترجمة جاهزة للنشر.", "The translation is ready to publish."), t("بناء الحزمة", "Build the pack"), () => go("pack")];
  return null;
}
let nextAction = null;

function renderRunStrip() {
  const { status } = view;
  const { running, paused, stopping, discovering, queued } = status;
  if (!running) runTotal = 0;
  else runTotal = Math.max(runTotal, queued);
  $("run-strip").hidden = !(running || discovering || (busy && busyText));
  $("pause").hidden = $("stop").hidden = !running;
  $("stop-discovery").hidden = !discovering;
  $("stop-discovery").disabled = Boolean(status.discovery_stopping);
  $("stop-discovery").textContent = status.discovery_stopping ? t("جارٍ الإيقاف…", "Stopping…") : t("إيقاف البحث", "Stop searching");
  $("stop").disabled = $("pause").disabled = stopping;
  $("stop").textContent = stopping ? t("جارٍ الإيقاف…", "Stopping…") : t("إيقاف", "Stop");
  $("pause").textContent = paused ? t("استئناف", "Resume") : t("إيقاف مؤقت", "Pause");
  let text = busyText;
  if (running) {
    const done = `${number(runTotal - queued)} / ${number(runTotal)}`;
    text = paused ? t(`الترجمة متوقفة مؤقتاً: ${iso(done)}`, `Translation paused: ${done}`) : t(`جارٍ الترجمة: ${iso(done)}`, `Translating: ${done}`);
    $("run-progress").value = runTotal ? (runTotal - queued) / runTotal : 0;
  } else {
    $("run-progress").removeAttribute("value");
    const step = (status.agent_steps ?? []).find((s) => s.status === "running");
    if (discovering) text = step ? (view.prefs.english ? step.title_en : step.title_ar) : t("جارٍ التعرّف على الشخصيات…", "Finding the characters…");
  }
  if ($("run-text").textContent !== text) $("run-text").textContent = text;
}

/** Everything that depends on the line counts or on whether work is running. */
function renderStatus() {
  const { status, title, knowledge, report } = view;
  const { total, passed, waiting, redo, running } = status;
  const rest = total - passed - status.review - status.failed;

  $("nav-home").textContent = title || (view.file_mode ? t("ملف واحد", "Single file") : t("لم تُختر", "Not chosen"));
  $("nav-cast").textContent = knowledge.characters.length ? count(knowledge.characters.length, "character") : "";
  $("nav-review").textContent = total ? t(`${number(passed)} من ${number(total)}`, `${number(passed)} of ${number(total)}`) : "";
  $("nav-pack").textContent = title && view.settings.release ? t(`الإصدار ${view.settings.release}`, `Release ${view.settings.release}`) : "";
  for (const [page, done] of [["home", total > 0], ["cast", knowledge.characters.length > 0], ["review", total > 0 && passed > 0 && !waiting && !status.review]]) {
    document.querySelector(`#steps [data-page=${page}]`).toggleAttribute("data-done", done);
  }
  $("nav-model").textContent = view.prefs.model || t("اختر نموذج الترجمة", "Choose a model");
  $("model-button").title = t("نموذج الترجمة", "Translation model");
  $("model-dot").classList.toggle("on", Boolean(view.prefs.model));

  const next = nextStep();
  $("next").hidden = !next;
  if (next) {
    [$("next-text").textContent, $("next-button").textContent, nextAction] = next;
  }

  for (const id of ["meter", "home-meter"]) {
    for (const [name, value] of [["passed", passed], ["review", status.review], ["failed", status.failed], ["rest", rest]]) {
      $(id).querySelector(`.${name}`).style.flexGrow = value;
    }
  }

  $("review-empty").hidden = total > 0;
  $("review-body").hidden = $("run-actions").hidden = total === 0;
  $("need-model").hidden = Boolean(view.prefs.model);
  $("translate").hidden = running;
  $("translate").textContent = waiting ? t(`ترجمة ${count(waiting, "line", true)}`, `Translate ${count(waiting, "line")}`) : t("لا سطور تنتظر الترجمة", "No lines waiting");
  $("redo").hidden = running || review.filter !== "review" || !redo;
  $("redo").textContent = t(`إعادة ترجمة ${count(redo, "line", true)}`, `Translate ${count(redo, "line")} again`);
  $("check").hidden = running || !passed;
  $("export-lines").hidden = !view.file_mode;
  $("saved").textContent = status.save_error ? t("تعذر الحفظ التلقائي", "Autosave failed")
    : view.file_mode ? (status.dirty ? t("غير محفوظ", "Not saved") : "")
    : status.dirty ? t("سيُحفظ خلال ثوانٍ", "Saving in a few seconds") : t("محفوظ", "Saved");

  const filters = [
    ["all", t("الكل", "All"), total],
    ["untranslated", t("غير مترجم", "Untranslated"), rest + status.failed],
    ["review", t("للمراجعة", "Needs review"), status.review],
    ["done", t("مترجم", "Translated"), passed],
  ];
  if (!$("filters").childElementCount) {
    $("filters").append(...filters.map(([id]) => h("button", { type: "button", onclick: () => setFilter(id) }, h("span"), h("b"))));
  }
  all("button", $("filters")).forEach((node, i) => {
    node.firstChild.textContent = filters[i][1];
    node.lastChild.textContent = number(filters[i][2]);
    node.ariaPressed = String(review.filter === filters[i][0]);
  });

  if (review.speaker && !(review.speaker in view.characters)) review.speaker = "";
  const speakers = Object.entries(view.characters).filter(([name, lines]) => lines || name === review.speaker).sort((a, b) => b[1] - a[1]);
  if (document.activeElement !== $("by-character")) {
    $("by-character").replaceChildren(
      option("", t("كل الشخصيات", "All characters")),
      ...speakers.map(([name, lines]) => option(name, `${name} (${number(lines)})`)));
    $("by-character").value = review.speaker;
  }

  $("report").hidden = !report || running || reportClosed;
  if (report) {
    const issues = Object.entries(report.issues).map(([issue, n]) => `${issue} (${number(n)})`);
    $("report-text").replaceChildren(
      report.left ? t(`أوقفت الترجمة وبقي ${count(report.left, "line")}. `, `Translation stopped with ${count(report.left, "line")} left. `) : t("انتهت الترجمة. ", "Translation finished. "),
      t(`من أول مرة: ${number(report.first_try)}، بعد إصلاح تلقائي: ${number(report.repaired)}، تحتاج قرارك: ${number(report.review)}، فشلت: ${number(report.failed)}.`,
        `First try: ${number(report.first_try)}, repaired automatically: ${number(report.repaired)}, need your decision: ${number(report.review)}, failed: ${number(report.failed)}.`),
      ...(issues.length ? [h("small", { textContent: t("مشاكل المسودات الأولى: ", "Problems in first drafts: ") + listed(issues) })] : []));
    $("answer").hidden = !status.review;
    $("answer").textContent = t(`مراجعة ${count(status.review, "line", true)}`, `Review ${count(status.review, "line")}`);
  }
  renderLog();
  renderRunStrip();
  $("select-all").textContent = t(`تحديد النتائج للترجمة (${number(review.total)})`, `Select results (${number(review.total)})`);

  $("pack-lines").textContent = passed ? t(`${count(passed, "line")}. السطور التي تحتاج مراجعة لا تدخل الحزمة.`, `${count(passed, "line")}. Lines that need review are left out.`) : t("لم يُترجم أي سطر بعد.", "No line is translated yet.");
  $("file-path").textContent = view.source_file ?? "";
  $("file-text").hidden = !view.source_file;
  $("file-empty").hidden = Boolean(view.source_file);
  sync();
}

/** Enables only what can be used now. */
function sync() {
  const { status } = view;
  const idle = !busy && !status.running;
  all("[data-idle], .game").forEach((node) => (node.disabled = !idle));
  $("import").disabled = !idle || !status.total;
  $("translate").disabled = !idle || !status.waiting || !view.prefs.model;
  $("redo").disabled = !idle || !view.prefs.model;
  $("page-back").disabled = review.page === 0;
  $("page-next").disabled = review.page + 1 >= review.pages;
  $("export-lines").disabled = !idle || !status.passed;
  all("#page-cast .tab :is(input:not([type=search]), select:not(#cast-filter), textarea)").forEach((field) => (field.disabled = busy));
  $("online").disabled = busy || !view.settings.title;
  $("wiki-search").disabled = !idle || !$("wiki-address").value.trim();
  $("group-add").disabled = busy || !$("group-name").value.trim();
  $("place-add").disabled = busy || !$("place-name").value.trim();
  $("add-character").querySelector("button").disabled = busy || !$("new-character").value.trim();
  const fromFiles = $("pack-form").elements.source.value === "files";
  const blocked = fromFiles
    ? view.pack_files.length ? "" : t("اختر الملفات المترجمة أولاً.", "Choose the translated files first.")
    : status.passed ? "" : t("ترجم سطراً واحداً على الأقل أولاً.", "Translate at least one line first.");
  $("pack-blocked").textContent = status.running ? t("انتظر انتهاء الترجمة أو أوقفها.", "Wait for the translation to finish, or stop it.") : blocked;
  all("input, select", $("pack-form")).forEach((field) => {
    if (field.name && field.name !== "source") field.disabled = !idle;
  });
  $("pack-fix").hidden = fromFiles || Boolean(status.passed);
  $("pack-fix").dataset.go = status.total ? "review" : "home";
  const token = view.catalog_token_saved || $("catalog-token").value.trim();
  $("upload-blocked").textContent = token ? "" : t("أدخل رمز النشر أولاً.", "Enter the publish token first.");
  $("save-pack").disabled = !idle || Boolean(blocked);
  $("upload-pack").disabled = !idle || Boolean(blocked) || !token;
  $("key-save").disabled = !$("model-key").value.trim();
  $("analyze-file").disabled = !idle || !/\.(json|csv|po|xml|ini|lang)$/i.test(view.source_file ?? "");
  $("export-file").disabled = !idle || !view.source_file;
  review.rows.forEach((row) => row.node && lockRow(row));
}

/* ---------- step 3: lines ---------- */

const STATES = {
  Pending: ["غير مترجم", "Untranslated"],
  Passed: ["مترجم", "Translated"],
  NeedsReview: ["للمراجعة", "Needs review"],
  Failed: ["فشل", "Failed"],
};
// Display only; the app checks the real rule when a line is edited.
const TOKENS = /(\{\{.+?\}\}|\{[^{}]+\}|<[/!a-z][^>]*>|%(?:\d+\$)?[-+#0-9.]*[a-z])/gi;

function rowNode(row) {
  const { entry } = row;
  const source = h("p", { dir: "auto", className: "source" });
  entry.source.split(TOKENS).forEach((part, i) => part && source.append(i % 2 ? h("mark", { textContent: part }) : part));
  row.node = h("div", { className: "line" },
    h("input", { type: "checkbox", ariaLabel: t("تحديد للترجمة", "Select to translate"), onchange: (e) => editRow(row, { selected: e.target.checked }) }),
    h("div", {}, source, h("div", { className: "about" },
      h("span", { className: "state" }),
      h("bdi", { className: "who" }),
      h("span", { className: "tag" }),
      h("span", { textContent: row.type ? t(...TYPES[row.type]) : "" }),
      h("bdi", { className: "key", dir: "ltr", textContent: entry.key, title: entry.file }))),
    h("div", {},
      h("textarea", { dir: "rtl", lang: "ar", spellcheck: false, rows: 1, value: entry.translation, ariaLabel: `${t("الترجمة", "Translation")}: ${entry.key}`, oninput: (e) => editRow(row, { translation: e.target.value }) }),
      h("div", { className: "note" }, h("p", { dir: "auto" }),
        button(t("اعتماد", "Accept"), () => accept(row), { className: "accept" }),
        h("div", { className: "answer" },
          h("input", { type: "text", dir: "auto", placeholder: t("اكتب إجابتك على السؤال", "Type your answer to the question"), ariaLabel: t("إجابتك", "Your answer"),
            onchange: (e) => editRow(row, { answer: e.target.value }),
            onkeydown: (e) => { if (e.key === "Enter" && !e.ctrlKey) { e.preventDefault(); answerLine(row, e.target.value); } } }),
          button(t("أعد الترجمة بإجابتي", "Translate again with my answer"), () => answerLine(row, row.node.querySelector(".answer input").value))))));
  row.node.addEventListener("focusin", () => activate(row));
  row.node.addEventListener("click", () => activate(row));
  updateRow(row);
  return row.node;
}

/** The dialect the line will really get; its own choice wins. */
function lineVoice(entry) {
  if (entry.accent_override) return { id: entry.accent_override, from: t("خاصة بهذا السطر", "set on this line") };
  const known = knownCharacter(entry.character);
  return effectiveAccent({
    accent: known?.accent || "",
    groups: known?.groups?.length ? known.groups : (entry.groups ?? "").split(",").map((s) => s.trim()).filter(Boolean),
    place: known?.place || entry.place || "",
  }, view.prefs.accent_assignments);
}

function updateRow(row) {
  const { entry, node } = row;
  node.dataset.state = entry.status;
  node.querySelector(".state").textContent = entry.redo ? t("تُعاد ترجمته", "Will be redone") : t(...STATES[entry.status]);
  node.querySelector(".who").textContent = entry.character;
  const voice = node.querySelector(".about .tag");
  const { id } = lineVoice(entry);
  voice.textContent = accentName(id);
  toned(voice, id);
  node.querySelector(".note p").textContent = entry.status === "Failed"
    ? (row.problem || t("لم يرد خادم النموذج على هذا السطر. التفاصيل في سجل العمل.", "The model server gave no answer for this line. See the work log."))
    : (row.problem ?? "");
  node.querySelector(".accept").hidden = !(entry.status === "NeedsReview" && entry.translation.trim());
  node.querySelector("[type=checkbox]").checked = entry.selected;
  fill(node.querySelector("textarea"), entry.translation);
  node.querySelector(".answer").hidden = !row.question;
  fill(node.querySelector(".answer input"), entry.answer ?? "");
  lockRow(row);
  if (review.active === row) renderResolved(row);
}

async function answerLine(row, answer) {
  if (busy || view.status.running) return;
  if (!answer.trim()) return say(t("اكتب الإجابة أولاً.", "Type the answer first."));
  if (!view.prefs.model) return go("model");
  await editRow(row, { answer });
  run("", t("تعذر بدء الترجمة", "Translation could not start"), async () => {
    reportClosed = false;
    await invoke("start_translation", { review: true, only: row.index });
  });
}

function lockRow(row) {
  const locked = busy || row.locked;
  row.node.classList.toggle("locked", row.locked);
  row.node.querySelector("textarea").readOnly = locked;
  row.node.querySelector("[type=checkbox]").disabled = row.node.querySelector(".accept").disabled = locked;
  row.node.querySelector(".answer input").readOnly = locked;
  row.node.querySelector(".answer button").disabled = locked || view.status.running;
}

function activate(row) {
  if (row && review.active === row) return;
  review.active?.node.classList.remove("active");
  review.active = row;
  $("line-tools").classList.toggle("off", !row);
  $("line-hint").hidden = Boolean(row);
  $("line-character").value = row?.entry.character ?? "";
  $("line-file").textContent = row?.entry.file ?? "";
  if (!row) return $("line-accent").replaceChildren();
  row.node.classList.add("active");
  fillAccents($("line-accent"), row.entry.accent_override, t("لهجة الشخصية أو اللعبة", "Character's or game's"));
  renderResolved(row);
}

function renderResolved(row) {
  const voice = lineVoice(row.entry);
  $("line-resolved").textContent = `${accentName(voice.id)}${t("، ", ", ")}${voice.from}`;
  toned($("line-resolved"), voice.id);
  $("line-resolved").hidden = !voice.id;
}

async function editRow(row, edit) {
  try {
    const result = await invoke("edit_row", { index: row.index, edit });
    // A newer keystroke is already on its way; its own answer will follow.
    if ("translation" in edit && row.node.querySelector("textarea").value !== edit.translation) return;
    Object.assign(row, result.row);
    view.status = result.status;
    updateRow(row);
    if (hintFor === row.index && row.entry.status === "Passed") say("");
    renderStatus();
  } catch (error) {
    showError(t("تعذر حفظ التعديل", "The edit could not be saved"), String(error));
  }
}

/** Takes the draft as it stands and moves on; a draft with a broken token stays. */
async function accept(row) {
  const text = row.node.querySelector("textarea").value;
  if (row.entry.status === "NeedsReview" && text.trim() && !row.locked) {
    await editRow(row, { translation: text });
    if (row.entry.status !== "Passed") {
      say(t("أصلح الرموز المظللة أولاً، ثم اعتمد السطر.", "Fix the highlighted parts first, then accept the line."));
      hintFor = row.index;
      return;
    }
  }
  activate(row);
  step(1);
}

const query = () => ({ filter: review.filter, search: $("search").value, speaker: review.speaker || null });
let rowsAsked = 0;

async function loadRows({ page = review.page, after = null, focus = null } = {}) {
  const asked = ++rowsAsked;
  let result;
  try {
    result = await invoke("rows", { ...query(), page, after });
  } catch (error) {
    return showError(t("تعذرت قراءة السطور", "The lines could not be read"), String(error));
  }
  // A later search or page change has already replaced this one.
  if (asked !== rowsAsked) return;
  const editing = $("lines").contains(document.activeElement) ? review.active?.index : null;
  const top = review.page === result.page && after === null && !focus ? $("lines").scrollTop : 0;
  activate(null);
  Object.assign(review, result);
  $("lines").replaceChildren(...review.rows.map(rowNode));
  if (!review.rows.length) {
    $("lines").append(h("p", { className: "empty", textContent: review.filter === "review" && !$("search").value && !review.speaker
      ? t("لا شيء يحتاج مراجعتك الآن.", "Nothing needs your review right now.")
      : t("لا توجد سطور مطابقة. غيّر البحث أو اختر عرضاً آخر.", "No lines match. Change the search or choose another view.") }));
  }
  $("lines").scrollTop = top;
  $("page-number").max = review.pages;
  $("page-number").value = review.page + 1;
  $("page-count").textContent = t(`من ${number(review.pages)}`, `of ${number(review.pages)}`);
  renderStatus();
  if (focus === "last") focusRow(review.rows.at(-1));
  else if (focus === "next") focusRow(review.rows.find((row) => row.index > (after ?? -1)) ?? review.rows.at(-1));
  else if (editing !== null) review.rows.find((row) => row.index === editing)?.node.querySelector("textarea").focus({ preventScroll: true });
}

function focusRow(row) {
  if (!row) return;
  row.node.querySelector("textarea").focus({ preventScroll: true });
  row.node.scrollIntoView({ block: "center" });
}

function step(direction) {
  const next = review.rows[review.rows.indexOf(review.active) + direction];
  if (next) focusRow(next);
  else if (direction > 0 && review.active) loadRows({ after: review.active.index, focus: "next" });
  else if (direction < 0 && review.page > 0) loadRows({ page: review.page - 1, focus: "last" });
}

const TYPES = {
  dialogue: ["الحوارات", "Dialogue"], items: ["الأدوات والمهام", "Items and quests"], menus: ["القوائم والإعدادات", "Menus and settings"],
  names: ["أسماء الشخصيات والأشياء", "Character and item names"], places: ["أسماء الأماكن", "Place names"], controls: ["أزرار التحكم", "Controls"],
  system: ["الأونلاين والشكر", "Online and credits"], technical: ["رموز تقنية", "Technical codes"],
};

function renderTypes() {
  rebuild($("types"),
    h("p", { className: "quiet", textContent: t("ما لا تحدده يبقى بالإنجليزية داخل اللعبة.", "What you leave unticked stays in English in the game.") }),
    ...view.types.map((type) => {
      const box = h("input", { type: "checkbox", ariaLabel: t(...TYPES[type.id]), checked: type.selected === type.total, indeterminate: type.selected > 0 && type.selected < type.total, disabled: busy || view.status.running,
        onchange: async (e) => { await change("select_type", { id: type.id, selected: e.target.checked }); await loadRows(); } });
      return h("label", {}, box, h("span", { textContent: t(...TYPES[type.id]) }), h("small", { textContent: `${type.selected}/${type.total}` }));
    }));
  $("types-box").title = keptEnglish();
}

function setFilter(filter, focus) {
  review.filter = filter;
  return loadRows({ page: 0, focus });
}

function selectResults(selected) {
  run("", t("تعذر تغيير التحديد", "The selection could not be changed"), () => invoke("select_rows", { ...query(), selected }));
}

function translateLines(redo) {
  return run(t("جارٍ بدء الترجمة…", "Starting the translation…"), t("تعذر بدء الترجمة", "Translation could not start"), async () => {
    reportClosed = false;
    await invoke("start_translation", { review: redo });
  });
}

async function checkTranslations() {
  let damaged = 0;
  await run(t("جارٍ فحص الترجمات…", "Checking the translations…"), t("تعذر فحص الترجمات", "The translations could not be checked"), async () => {
    damaged = await invoke("check_translations");
    if (!damaged) say(t("كل الترجمات سليمة.", "All translations are sound."));
  });
  if (!damaged) return;
  review.speaker = "";
  await setFilter("review", "next");
  const text = t(`عدد السطور التي فيها مشاكل: ${number(damaged)}. نقلناها إلى «للمراجعة». هل يصلحها النموذج الآن؟`, `Lines with problems: ${number(damaged)}. They are now under “Needs review”. Should the model repair them now?`);
  if (await ask(text, t("إصلاحها بالنموذج", "Repair with the model"), t("سأراجعها بنفسي", "I will review them"))) translateLines(true);
}

/** Keeps counts, autosave state and visible lines fresh while work goes on. */
async function poll() {
  const before = view.status;
  const status = await invoke("status");
  if (busy) {
    const { log, discovering, discovery_stopping, agent_steps, agent_thoughts } = status;
    view.status = { ...view.status, log, discovering, discovery_stopping, agent_steps, agent_thoughts };
    renderLog();
    renderAgentLive();
    return renderRunStrip();
  }
  view.status = status;
  // A short run can end before the first poll sees it, leaving rows locked.
  if (before.running || review.rows.some((row) => row.locked)) {
    const fresh = await invoke("rows_at", { indices: review.rows.filter((row) => row.locked).map((row) => row.index) });
    for (const data of fresh) {
      const row = review.rows.find((r) => r.index === data.index);
      if (row?.locked) updateRow(Object.assign(row, data));
    }
  }
  if (before.running && !status.running) {
    await refreshView();
    say(view.report?.left ? t("أوقفت الترجمة.", "Translation stopped.") : t("انتهت الترجمة.", "Translation finished."));
    if (status.failed) showError(t("بعض السطور لم تُترجم", "Some lines were not translated"), status.log.slice(-20).join("\n"));
  }
  if (status.save_error && !before.save_error) showError(t("تعذر حفظ المشروع", "The project could not be saved"), status.save_error);
  if (JSON.stringify(before) !== JSON.stringify(status)) renderStatus();
}

/* ---------- actions ---------- */

/** Nothing typed or filtered in one project may carry into the next. */
function resetProject() {
  packFrom = askWiki = null;
  reportClosed = false;
  picked = "";
  castTab = "cast";
  editingAccent = false;
  activate(null);
  Object.assign(review, { filter: "all", speaker: "", page: 0, pages: 1, rows: [], total: 0 });
  $("lines").replaceChildren();
  for (const id of ["search", "cast-search", "group-search", "group-name", "place-name", "new-character", "wiki-address", "notes", "glossary"]) $(id).value = "";
  $("cast-filter").value = "speaking";
}

async function openGame(path) {
  if (busy || view.status.running || !(await keepFile())) return;
  resetProject();
  current = "home";
  await run(t("جارٍ قراءة ملفات اللعبة. قد يستغرق ذلك وقتاً مع الألعاب الكبيرة…", "Reading the game's files. Large games can take a while…"), t("تعذر فتح هذه اللعبة", "This game could not be opened"), async () => {
    view = await invoke("open_game", { path });
  });
  render();
  $("page-home").scrollTop = 0;
}

/** Another source language replaces every line, with its translation and edits. */
const mayReplace = async (language) =>
  !(view.status.total && language !== view.settings.source_lang) ||
  ask(t("تغيير اللغة المصدر يستبدل سطور المشروع، وستفقد ترجمتها وتعديلاتك عليها.", "Changing the source language replaces the project's lines, and their translation and your edits are lost."), t("استبدال السطور", "Replace the lines"));

async function extract() {
  const language = $("source-language").value;
  if (busy || !language || !(await mayReplace(language))) return;
  run(t("جارٍ استخراج النصوص…", "Extracting the text…"), t("تعذر استخراج النصوص", "The text could not be extracted"), async () => {
    view = await invoke("extract_text", { language });
    review.page = 0;
    const { total, waiting } = view.status;
    say(t(`عدد السطور: ${number(total)}. الجاهز للترجمة: ${number(waiting)}.`, `Lines found: ${number(total)}. Ready to translate: ${number(waiting)}.`));
  });
}

async function importTranslation() {
  if (busy) return;
  const overwrite = view.status.passed + view.status.review > 0 && (await ask(
    t("عندك ترجمات بالفعل. هل يستبدلها الملف المستورد أيضاً؟", "Some lines are already translated. Should the imported file replace them too?"),
    t("استبدال الكل", "Replace all"), t("ملء غير المترجمة فقط", "Fill untranslated only")));
  run(t("اختر ملف الترجمة…", "Choose the translation file…"), t("تعذر استيراد الترجمة", "The translation could not be imported"), async () => {
    const counts = await invoke("import_translations", { overwrite });
    if (counts && !counts[0] && !counts[1]) say(t("كل السطور المطابقة مترجمة بالفعل، فلم يتغير شيء.", "Every matching line is already translated; nothing changed."));
    else if (counts) say(t(`سطور مترجمة: ${number(counts[0])}. للمراجعة: ${number(counts[1])}.`, `Translated lines: ${number(counts[0])}. Need review: ${number(counts[1])}.`));
  });
}

async function autoSetup() {
  const source = $("source-language").value;
  if (!source || busy) return;
  if (!view.prefs.model) {
    go("model");
    return say(t("اختر نموذج الترجمة أولاً، ثم ارجع إلى خطوة «اللعبة».", "Choose a translation model first, then return to the Game step."));
  }
  if (!(await mayReplace(source))) return;
  if (view.status.total === 0 || source !== view.settings.source_lang) {
    await run(t("جارٍ استخراج النصوص…", "Extracting the text…"), t("تعذر استخراج النصوص", "The text could not be extracted"), async () => {
      view = await invoke("extract_text", { language: source });
    });
    if (!view.status.total) return;
  }
  go("cast");
  discover();
}

function discover() {
  askWiki = null;
  castTab = "cast";
  run(t("جارٍ التعرّف على الشخصيات…", "Finding the characters…"), t("تعذر التعرّف على الشخصيات", "The characters could not be looked up"), async () => {
    view = await invoke("discover_game");
    const { characters, places } = view.knowledge;
    say(t(
      `الشخصيات: ${number(characters.length)}. الأماكن: ${number(places.length)}.`,
      `Characters: ${number(characters.length)}. Places: ${number(places.length)}.`));
  }).then(() => view.wiki_missing && $("wiki-address").focus());
}

async function savePackSettings() {
  const { title, locale, release, target_lang, shape, shape_width, replace_font } = $("pack-form").elements;
  view = await invoke("save_pack_settings", { settings: {
    ...view.settings,
    title: title.value.trim() || view.settings.title,
    locale: locale.value.trim(),
    release: release.value.trim(),
    shape_width: Math.max(0, Math.trunc(Number(shape_width.value))) || view.settings.shape_width,
    ...(view.scan && { target_lang: target_lang.value, shape: shape.checked, replace_font: replace_font.checked }),
  } });
}

function packAction(text, failText, action) {
  run(text, failText, () => action($("pack-form").elements.source.value === "files"));
}

function exportFile() {
  run(t("اختر مكان الحفظ…", "Choose where to save…"), t("تعذر حفظ الملف", "The file could not be saved"), async () => {
    const saved = await invoke("export_file", { text: $("file-text").value });
    if (!saved) return;
    $("file-text").value = saved[1];
    say(t("حُفظ الملف:", "File saved:"), saved[0]);
  });
}

const on = (id, event, handler) => $(id).addEventListener(event, handler);
/** For commands that answer with nothing; their errors must still be seen. */
const quietly = (command, args) => invoke(command, args).catch((error) => showError(t("تعذر تنفيذ الأمر", "The command failed"), String(error))).then(poll);

function connect() {
  all("[data-page]").forEach((node) => node.addEventListener("click", () => go(node.dataset.page)));
  all("[data-go]").forEach((node) => node.addEventListener("click", () => go(node.dataset.go)));
  all("main form").forEach((form) => form.addEventListener("submit", (e) => e.preventDefault()));
  on("next-button", "click", () => nextAction?.());
  on("language", "click", async () => {
    say("");
    $("error").hidden = true;
    await savePrefs({ english: !view.prefs.english });
    if (current === "review") loadRows();
  });
  on("error-close", "click", () => ($("error").hidden = true));
  on("error-copy", "click", async () => {
    await navigator.clipboard.writeText($("error-detail").textContent);
    say(t("نُسخت التفاصيل.", "Details copied."));
  });

  on("choose-folder", "click", async () => {
    let path;
    await run(t("اختر مجلد اللعبة…", "Choose the game folder…"), t("تعذر اختيار المجلد", "The folder could not be chosen"), async () => (path = await invoke("choose_folder")));
    if (path) openGame(path);
  });
  on("open-last", "click", () => openGame(view.game_dir));
  on("game-search", "input", () => { renderGames(); sync(); });
  on("source-language", "change", renderFiles);
  on("lang-files", "toggle", renderFiles);
  on("auto-setup", "click", autoSetup);
  on("extract", "click", extract);
  on("import", "click", importTranslation);

  on("discover", "click", discover);
  on("stop-discovery", "click", () => quietly("stop_discovery"));
  on("cast-tabs", "click", (e) => {
    const node = e.target.closest("[data-tab]");
    if (!node) return;
    castTab = node.dataset.tab;
    render();
  });
  on("cast-search", "input", () => { renderPeople(); sync(); });
  on("cast-filter", "change", () => { renderPeople(); sync(); });
  on("people", "keydown", (e) => {
    const direction = { ArrowDown: 1, ArrowUp: -1 }[e.key];
    if (!direction) return;
    e.preventDefault();
    const rows = all("button[data-name]", $("people"));
    const next = rows[rows.indexOf(document.activeElement) + direction];
    if (!next) return;
    next.focus();
    pick(next.dataset.name);
  });
  on("new-character", "input", sync);
  on("add-character", "submit", () => {
    const name = $("new-character").value.trim();
    if (!name) return;
    $("new-character").value = "";
    const known = view.knowledge.characters.find((c) => same(c.name, name));
    picked = known?.name ?? name;
    $("cast-filter").value = "all";
    $("cast-search").value = "";
    confirmCharacter(picked, {});
  });
  on("group-search", "input", () => { renderAssignments(); sync(); });
  on("group-name", "input", sync);
  on("place-name", "input", sync);
  for (const [form, input, select, key] of [["group-form", "group-name", "group-accent", "group_accent_ids"], ["place-form", "place-name", "place-accent", "place_accent_ids"]]) {
    on(form, "submit", () => {
      const name = $(input).value.trim().toLowerCase();
      if (!name) return;
      $(input).value = "";
      saveAssignments({ [key]: { ...view.prefs.accent_assignments[key], [name]: $(select).value } });
    });
  }
  on("dialect-priority", "change", (e) => saveAssignments({ priority: e.target.value.split(",") }));
  on("reload-accents", "click", async () => {
    await change("reload_accents");
    say(t("أُعيد تحميل ملفات اللهجات.", "Dialect files reloaded."));
  });
  on("online", "change", (e) => savePrefs({ online: e.target.checked }));
  on("notes", "change", saveNotes);
  on("glossary", "change", saveNotes);
  on("wiki-address", "input", sync);
  on("wiki-ask", "submit", async () => {
    await saveNotes();
    // Asking for a wiki by its link is a request to go online.
    if (!view.prefs.online) await savePrefs({ online: true });
    discover();
  });
  on("wiki-skip", "click", () => {
    askWiki = false;
    render();
  });
  on("other-wiki", "click", () => {
    askWiki = true;
    render();
    $("wiki-address").focus();
  });
  on("open-wiki", "click", () => quietly("open_wiki"));

  on("translate", "click", () => translateLines(false));
  on("redo", "click", () => translateLines(true));
  on("check", "click", checkTranslations);
  on("pause", "click", () => quietly("pause_translation", { paused: !view.status.paused }));
  on("stop", "click", () => quietly("stop_translation"));
  on("answer", "click", () => { review.speaker = ""; setFilter("review", "next"); });
  on("report-close", "click", () => {
    reportClosed = true;
    renderStatus();
  });
  on("export-lines", "click", exportFile);
  let typing;
  on("search", "input", () => {
    clearTimeout(typing);
    typing = setTimeout(() => loadRows({ page: 0 }), 200);
  });
  on("by-character", "change", (e) => {
    review.speaker = e.target.value;
    loadRows({ page: 0 });
  });
  on("page-back", "click", () => loadRows({ page: review.page - 1 }));
  on("page-next", "click", () => loadRows({ page: review.page + 1 }));
  on("page-number", "change", (e) => loadRows({ page: Math.max(0, Math.trunc(Number(e.target.value)) - 1 || 0) }));
  on("select-all", "click", () => selectResults(true));
  on("select-none", "click", () => selectResults(false));
  on("line-character", "change", async (e) => {
    if (!review.active) return;
    await editRow(review.active, { character: e.target.value });
    await refreshView();
  });
  on("line-accent", "change", (e) => review.active && editRow(review.active, { accent_override: e.target.value }));

  document.addEventListener("click", (e) => all("details.pop[open]").forEach((box) => !box.contains(e.target) && (box.open = false)));
  document.addEventListener("keydown", (e) => {
    if ($("ask").open) return;
    const page = e.altKey && !e.ctrlKey && /^Digit[1-4]$/.test(e.code) ? ["home", "cast", "review", "pack"][e.code.slice(5) - 1] : null;
    if (page) go(page);
    else if (e.key === "Escape" && document.querySelector("details.pop[open]")) all("details.pop[open]").forEach((box) => (box.open = false));
    // e.code, so the shortcuts work with an Arabic keyboard layout.
    else if (e.ctrlKey && e.code === "KeyF" && current === "cast") $("cast-search").focus();
    else if (current !== "review" || !view.status.total) return;
    else if (e.ctrlKey && e.code === "KeyF") $("search").focus();
    else if (e.key === "F6" && review.active) ($("lines").contains(document.activeElement) ? $("line-character") : review.active.node.querySelector("textarea")).focus();
    else if (e.ctrlKey && e.key === "Enter" && review.active) accept(review.active);
    else if (e.ctrlKey && e.key === "ArrowDown") step(1);
    else if (e.ctrlKey && e.key === "ArrowUp") step(-1);
    else return;
    e.preventDefault();
  });

  $("pack-form").addEventListener("change", async (e) => {
    if (e.target.name === "source") packFrom = e.target.value;
    else if (e.target.name) await savePackSettings().catch((error) => showError(t("تعذر حفظ البيانات", "The details could not be saved"), String(error)));
    else return;
    render();
  });
  for (const [id, command] of [["choose-files", "choose_pack_files"], ["choose-originals", "choose_originals"]]) {
    on(id, "click", () => run("", t("تعذر الاختيار", "Choosing failed"), () => invoke(command)));
  }
  on("save-pack", "click", () => packAction(t("جارٍ بناء الحزمة…", "Building the pack…"), t("تعذر حفظ الحزمة", "The pack could not be saved"), async (fromFiles) => {
    await savePackSettings();
    const path = await invoke("save_pack", { fromFiles });
    if (path) say(t("حُفظت الحزمة:", "Pack saved:"), path);
    else say(t("لم تُحفظ الحزمة.", "The pack was not saved."));
  }));
  on("upload-pack", "click", () => packAction(t("جارٍ بناء الحزمة ورفعها…", "Building and uploading the pack…"), t("تعذر رفع الحزمة", "The pack could not be uploaded"), async (fromFiles) => {
    await savePackSettings();
    const pack = await invoke("upload_pack", { fromFiles, token: $("catalog-token").value });
    $("catalog-token").value = "";
    say(t(`رُفعت الحزمة. رقم النسخة ${pack.latest_version} من ${iso(pack.title)}.`, `Pack uploaded: version ${pack.latest_version} of ${pack.title}.`));
  }));
  on("catalog-url", "change", (e) => savePrefs({ catalog_url: e.target.value.trim() }));
  on("catalog-token", "input", sync);

  on("model-url", "change", (e) => {
    models = [];
    savePrefs({ model_url: e.target.value.trim() });
  });
  on("model", "change", (e) => savePrefs({ model: e.target.value.trim() }));
  on("workers", "change", (e) => savePrefs({ workers: Math.min(16, Math.max(1, Math.trunc(Number(e.target.value)) || 3)) }));
  on("model-key", "input", sync);
  const saveKey = (key, done) => run("", t("تعذر حفظ المفتاح", "The key could not be saved"), async () => {
    await invoke("save_model_key", { key });
    $("model-key").value = "";
    say(done);
  });
  on("key-form", "submit", () => $("model-key").value.trim() && saveKey($("model-key").value, t("حُفظ المفتاح.", "Key saved.")));
  on("key-delete", "click", async () => {
    if (await ask(t("حذف المفتاح المحفوظ لهذا العنوان؟", "Delete the saved key for this address?"), t("حذف المفتاح", "Delete the key"))) saveKey("", t("حُذف المفتاح.", "Key deleted."));
  });
  on("provider-presets", "click", async (e) => {
    const name = e.target.closest("[data-preset]")?.dataset.preset;
    const gemini = "https://generativelanguage.googleapis.com/v1beta/openai";
    const patch = {
      "gemini-flash": { model_url: gemini, model: "gemini-2.5-flash", workers: 6 },
      "gemini-pro": { model_url: gemini, model: "gemini-2.5-pro", workers: 4 },
      "lm-studio": { model_url: "http://127.0.0.1:1234/v1", model: "", workers: 2 },
      "openrouter": { model_url: "https://openrouter.ai/api/v1", model: "", workers: 6 },
    }[name];
    if (!patch) return;
    models = [];
    await savePrefs(patch);
    if (name === "lm-studio") {
      say(t("اختير LM Studio على جهازك، ولا يحتاج مفتاحاً. اضغط «البحث عن النماذج».", "LM Studio on this PC needs no key. Press Find models."));
    } else {
      say(t("الصق مفتاح API واضغط «حفظ المفتاح»، ثم اختر النموذج.", "Paste your API key, save it, then choose the model."));
      if (!view.model_key_saved) $("model-key").focus();
    }
  });
  on("find-models", "click", () => run(t("جارٍ سؤال خادم النماذج…", "Asking the model server…"), t("تعذر الوصول إلى خادم النماذج", "The model server could not be reached"), async () => {
    const nextUrl = $("model-url").value.trim();
    const nextModel = $("model").value.trim();
    if (nextUrl !== view.prefs.model_url || nextModel !== view.prefs.model) {
      view = await invoke("save_preferences", { prefs: { ...view.prefs, model_url: nextUrl, model: nextModel } });
    }
    models = await invoke("find_models");
    say(t(`عدد النماذج: ${number(models.length)}. اختر واحداً من القائمة.`, `Models found: ${number(models.length)}. Pick one from the list.`));
  }));

  on("open-file", "click", async () => {
    if (!(await keepFile())) return;
    run(t("اختر الملف…", "Choose the file…"), t("تعذر فتح الملف", "The file could not be opened"), async () => {
      const text = await invoke("open_file");
      if (text !== null) $("file-text").value = text;
    });
  });
  on("analyze-file", "click", async () => {
    if (!(await keepFile())) return;
    run("", t("تعذرت قراءة سطور الملف", "The file's lines could not be read"), async () => {
      view = await invoke("analyze_file", { text: $("file-text").value });
      resetProject();
      current = "review";
    });
  });
  on("export-file", "click", exportFile);
}

async function start() {
  view = await invoke("state");
  $("file-text").value = await invoke("file_text");
  if (view.status.running) current = "review";
  else if (view.file_mode) current = "file";
  connect();
  render();
  if (current === "review") loadRows();
  setInterval(() => poll().catch(() => {}), 1000);
  try {
    games = await invoke("list_games");
  } catch (error) {
    games = [];
    showError(t("تعذر البحث عن الألعاب", "Looking for games failed"), String(error));
  }
  renderGames();
  sync();
}
start();
