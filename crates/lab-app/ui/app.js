"use strict";
// Game text is untrusted: it only ever reaches the page as text nodes and field values.
const { invoke } = window.__TAURI__.core;
const $ = (id) => document.getElementById(id);
const all = (selector, root = document) => [...root.querySelectorAll(selector)];

let view;
let games = null;
let models = [];
let busy = false;
let current = "game";
let packFrom = null;
let reportClosed = false;
/** null follows the last lookup; the user can open or close the wiki question. */
let askWiki = null;
const review = { filter: "all", page: 0, pages: 1, rows: [], total: 0, active: null };

/* ---------- language and small helpers ---------- */

const t = (ar, en) => (view.prefs.english ? en : ar);
const number = (n) => n.toLocaleString("en-US");
// Arabic forms: one, two, few (3-10), many (11-99), other.
const NOUNS = {
  line: [["سطر واحد", "سطران", "سطور", "سطراً", "سطر"], ["line", "lines"]],
  file: [["ملف واحد", "ملفان", "ملفات", "ملفاً", "ملف"], ["file", "files"]],
  language: [["لغة واحدة", "لغتان", "لغات", "لغة", "لغة"], ["language", "languages"]],
  character: [["شخصية واحدة", "شخصيتان", "شخصيات", "شخصية", "شخصية"], ["character", "characters"]],
  time: [["مرة واحدة", "مرتين", "مرات", "مرة", "مرة"], ["time", "times"]],
};
function count(n, noun) {
  const [ar, en] = NOUNS[noun];
  if (view.prefs.english) return `${number(n)} ${en[n === 1 ? 0 : 1]}`;
  if (n === 1 || n === 2) return ar[n - 1];
  const form = { few: 2, many: 3 }[new Intl.PluralRules("ar").select(n)] ?? 4;
  return `${number(n)} ${ar[form]}`;
}

function h(tag, props = {}, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children.filter((child) => child != null && child !== false));
  return node;
}
const ltr = (text) => h("bdi", { dir: "ltr", textContent: text });
const option = (value, textContent) => h("option", { value, textContent });
const listed = (items) => items.filter(Boolean).join(t("، ", ", "));

/** Sets a field unless the user is typing in it. */
function fill(field, value) {
  if (document.activeElement !== field) field.value = value;
}

/** Replaces a list but keeps keyboard focus, and unsaved typing, in the same place. */
function rebuild(box, ...nodes) {
  const fields = () => all("input, select, button, textarea, summary", box);
  const before = document.activeElement;
  const at = fields().indexOf(before);
  box.replaceChildren(...nodes);
  const after = at < 0 ? null : fields()[Math.min(at, fields().length - 1)];
  if (!after) return;
  if (before.type === "text" && after.type === "text") after.value = before.value;
  after.focus();
}

function accentName(id) {
  const accent = view.accents.find((a) => a.id === id);
  if (!accent) return t("غير محددة", "Not set");
  return view.prefs.english && /[^\x00-\x7f]/.test(accent.name) ? accent.id.replaceAll("_", " ") : accent.name;
}

function fillAccents(select, value, inherited) {
  select.replaceChildren(
    ...(inherited ? [option("", inherited)] : []),
    ...view.accents.map((a) => option(a.id, accentName(a.id))),
  );
  select.value = value;
  return select;
}

/* ---------- messages, errors, questions ---------- */

function say(text, kind = "done", detail = "") {
  $("message").className = text ? kind : "";
  $("message").replaceChildren(...(text ? [text] : []), ...(detail ? [ltr(detail)] : []));
}

// Plain explanations for the technical errors the app reports.
const HINTS = [
  [/no supported translation files|without loose text|no text was found/, "لم نجد في هذا المجلد نصوصاً يعرف البرنامج قراءتها. تأكد أنك اخترت مجلد اللعبة الرئيسي. وإذا كانت لديك ملفات مترجمة جاهزة فيمكنك بناء حزمة منها.", "No text this app can read was found in this folder. Check that you chose the game's main folder. If you already have translated files, you can pack those instead."],
  [/could not be read/, "عرفنا اللعبة، لكن نصوصها محفوظة بطريقة لا يقرؤها البرنامج بعد.", "The game was recognised, but its text is stored in a way this app cannot read yet."],
  [/game folder does not exist/, "المجلد لم يعد موجوداً. اختر مجلد اللعبة من جديد.", "The folder is no longer there. Choose the game folder again."],
  [/saved project is damaged/, "ملف المشروع المحفوظ لهذه اللعبة تالف. لم نغيّره حتى تتمكن من استعادته.", "The saved project for this game is damaged. It was left untouched so you can recover it."],
  [/no line has passed/, "ترجم سطراً واحداً على الأقل قبل بناء الحزمة.", "Translate at least one line before building the pack."],
  [/no line in this file matches/, "لا يوجد في الملف أي سطر يطابق نصوص هذه اللعبة. تأكد أنه ملف اللعبة نفسها.", "Nothing in this file matches this game's text. Check that it belongs to the same game."],
  [/no top-level JSON|must be an object|expected (value|a JSON)|at line \d/, "محتوى الملف ليس JSON من مفاتيح ونصوص.", "The file is not a JSON map of keys and texts."],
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
  $("error-hint").textContent = hint ? t(hint[1], hint[2]) : "";
  $("error-detail").textContent = detail;
  $("error-detail").hidden = !detail;
  $("error").hidden = false;
  say("");
}

/** Runs one operation at a time, with a visible busy state and one place for errors. */
async function run(busyText, failText, operation) {
  if (busy) return;
  busy = true;
  $("error").hidden = true;
  if (busyText) say(busyText, "busy");
  sync();
  try {
    await operation();
    if ($("message").className === "busy") say("");
  } catch (error) {
    showError(failText, String(error));
  } finally {
    busy = false;
    await refreshView();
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
  if ($("message").className === "done") say("");
  render();
  if (page === "review") loadRows();
  document.querySelector(`#page-${page} h1`).focus();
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
  all("[data-page]").forEach((button) => {
    if (button.dataset.page === current) button.setAttribute("aria-current", "step");
    else button.removeAttribute("aria-current");
  });
  $("character-names").replaceChildren(...Object.keys(view.characters).map((name) => option(name, name)));
  renderGames();
  renderText();
  renderTypes();
  renderKnow();
  renderVoices();
  renderPack();
  renderModel();
  renderStatus();
}

function renderGames() {
  $("last-path").textContent = view.game_dir;
  $("open-last").hidden = !view.game_dir || Boolean(view.scan);
  $("games-note").textContent =
    games === null ? t("جارٍ البحث عن الألعاب…", "Looking for games…")
    : games.length ? "" : t("لم نجد ألعاباً مثبتة. اختر مجلد اللعبة بنفسك.", "No installed games were found. Choose the game folder yourself.");
  rebuild($("games"), ...(games ?? []).map((game) => {
    const open = view.title && view.game_dir === game.path;
    return h("li", {},
      h("button", { type: "button", className: "game", onclick: () => openGame(game.path), ariaCurrent: open ? "true" : null },
        h("b", { dir: "auto", textContent: game.title }),
        h("small", {}, ltr(game.store), open && t("، مفتوحة الآن", ", open now")),
        h("bdi", { className: "path", dir: "ltr", textContent: game.path })));
  }));
}

const chosenLanguage = () => document.querySelector("#languages input:checked")?.value;

function renderText() {
  const { scan, status, settings } = view;
  $("text-found").hidden = !scan;
  $("text-empty").hidden = Boolean(scan);
  $("text-to-pack").hidden = !view.title;
  $("text-empty-note").textContent = busy
    ? t("جارٍ قراءة ملفات اللعبة. قد يستغرق ذلك بعض الوقت مع الألعاب الكبيرة.", "Reading the game's files. Large games can take a while.")
    : view.title
      ? t("لم نتمكن من قراءة نصوص هذه اللعبة. جرّب مجلداً آخر، أو ابنِ حزمة من ملفات مترجمة جاهزة.", "This game's text could not be read. Try another folder, or pack finished translated files.")
      : t("اختر لعبة أولاً، وستظهر هنا لغاتها وأماكن ملفات نصوصها.", "Choose a game first. Its languages and the places of its text files will appear here.");
  if (!scan) return;
  $("scan-title").textContent = view.title;
  $("scan-engine").textContent = [scan.engine, scan.detail].filter(Boolean).join(" ");
  $("scan-root").textContent = scan.root;
  const chosen = $("languages").dataset.root === scan.root ? chosenLanguage() : null;
  const opened = all("#languages details[open]").map((d) => d.dataset.code);
  $("languages").dataset.root = scan.root;
  rebuild($("languages"), ...scan.languages.map((language) => languageRow(language, chosen ?? settings.source_lang, opened)));
  const shipped = scan.languages.some((l) => l.code === settings.target_lang);
  $("target-note").replaceChildren(
    ...(shipped
      ? [t("ستظهر العربية في اللعبة مكان اللغة ", "Arabic will replace this language in the game: "), ltr(settings.target_lang)]
      : [t("ستُضاف العربية إلى اللعبة كلغة جديدة بالرمز ", "Arabic will be added to the game as a new language: "), ltr(settings.target_lang)]),
    t(". يمكنك تغيير ذلك في صفحة الحزمة.", ". You can change this on the Pack page."),
  );
  const extracted = status.total > 0;
  $("extract").textContent = extracted ? t("إعادة استخراج النصوص", "Extract the text again") : t("استخراج النصوص", "Extract the text");
  $("extract").classList.toggle("primary", !extracted);
  $("text-next").hidden = $("import").hidden = $("import-note").hidden = !extracted;
}

function languageRow(language, chosen, opened) {
  const list = h("ul", { className: "paths", dir: "ltr" });
  // Some games have thousands of files; build the list only when it is opened.
  const open = () => list.childElementCount || list.append(...language.files.map((file) => h("li", { textContent: file })));
  const details = h("details", { open: opened.includes(language.code) },
    h("summary", { textContent: t("عرض أماكن الملفات", "Show where the files are") }), list);
  details.dataset.code = language.code;
  details.addEventListener("toggle", open);
  if (details.open) open();
  return h("div", { className: "language" },
    h("label", { className: "choice" },
      h("input", { type: "radio", name: "source-language", value: language.code, checked: language.code === chosen }),
      h("span", {}, h("b", {}, ltr(language.code)), h("small", { textContent: count(language.files.length, "file") }))),
    details);
}

/* ---------- know the game ---------- */

const GENDERS = { unknown: ["غير معروف", "Unknown"], male: ["ذكر", "Male"], female: ["أنثى", "Female"], non_binary: ["غير ذلك", "Non-binary"] };
const SOURCES = { user: ["أضفته أنت", "added by you"], fandom: ["من الويكي", "from the wiki"], model: ["استنتجه النموذج", "inferred by the model"], text: ["من نص اللعبة", "from the game's text"] };
const sourceName = (source) => (SOURCES[source] ? t(...SOURCES[source]) : source);
const confirmCharacter = (character, edit) => change("confirm_character", { character: { ...character, ...edit } });
const saveNotes = () => change("save_notes", { notes: $("notes").value, glossary: $("glossary").value, wikiAddress: $("wiki-address").value });

function renderKnow() {
  const { knowledge, settings, unclear } = view;
  const { characters, places, wiki } = knowledge;
  $("know-empty").hidden = view.status.total > 0;
  $("know-body").hidden = !view.status.total;
  const searched = Boolean(wiki || places.length || characters.some((c) => c.source !== "text"));
  $("online").checked = view.prefs.online && Boolean(settings.title);
  $("online-note").replaceChildren(...(settings.title
    ? [t("في Fandom وWikipedia. يُرسل اسم اللعبة فقط: ", "On Fandom and Wikipedia. Only the game's name is sent: "), h("bdi", { textContent: settings.title })]
    : [t("غير متاح لملف منفصل بدون لعبة.", "Not available for a loose file without a game.")]));
  const asking = askWiki ?? view.wiki_missing;
  $("discover").textContent = searched ? t("البحث من جديد", "Search again") : t("بدء التعرّف على اللعبة", "Start getting to know the game");
  $("discover").classList.toggle("primary", !searched);
  $("discover").hidden = asking;
  $("know-next").textContent = searched ? t("التالي: اللهجات", "Next: dialects") : t("تخطي هذه الخطوة", "Skip this step");
  $("know-next").classList.toggle("primary", searched && !asking);

  $("wiki-ask").hidden = !asking;
  fill($("wiki-address"), knowledge.wiki_address);
  $("wiki-ask-note").textContent = view.wiki_missing
    ? knowledge.wiki_address
      ? t("لم نجد شخصيات في هذا الرابط. تأكد أنه رابط ويكي اللعبة نفسها.", "No characters were found at this link. Check that it is this game's own wiki.")
      : t("لم نجد ويكي لهذه اللعبة. إذا كنت تعرف واحداً على Fandom أو wiki.gg أو غيرهما فالصق رابطه هنا.", "No wiki was found for this game. If you know one on Fandom, wiki.gg or elsewhere, paste its link here.")
    : t("الصق رابط أي صفحة من الويكي الصحيح.", "Paste the link of any page in the right wiki.");
  $("wiki").hidden = !wiki;
  if (wiki) {
    $("open-wiki").textContent = wiki.title;
    $("open-wiki").title = wiki.url;
    $("wiki-provider").replaceChildren(ltr(wiki.provider), t("، يفتح في المتصفح", ", opens in your browser"));
    $("other-wiki").hidden = asking;
    $("wiki-summary").textContent = wiki.summary;
  }

  const open = characters.filter((c) => unclear.includes(c.name));
  $("questions").hidden = !open.length;
  rebuild($("question-list"), ...open.map((character) => h("li", {},
    h("div", {}, h("b", { dir: "auto", textContent: character.name }),
      h("small", { textContent: t(`يظهر ${count(character.mentions, "time")}`, `appears ${count(character.mentions, "time")}`) }),
      character.samples[0] && h("q", { dir: "auto", textContent: character.samples[0] })),
    h("div", { className: "actions", role: "group", ariaLabel: character.name },
      ...["male", "female"].map((gender) => h("button", { type: "button", textContent: t(...GENDERS[gender]), onclick: () => confirmCharacter(character, { gender }) })),
      h("button", { type: "button", textContent: t("ليس شخصية", "Not a character"), onclick: () => change("dismiss_character", { name: character.name }) })))));

  $("characters-empty").hidden = characters.length > 0;
  $("characters").hidden = !characters.length;
  rebuild($("characters").tBodies[0], ...[...characters].sort((a, b) => b.mentions - a.mentions).map(characterRow));
  $("places").hidden = !places.length;
  $("places-title").textContent = t(`أماكن وأسماء أخرى (${number(places.length)})`, `Places and other names (${number(places.length)})`);
  $("place-list").replaceChildren(...places.map((place) => h("li", {}, h("b", { dir: "auto", textContent: place.name }), h("small", { textContent: sourceName(place.source) }))));
  fill($("notes"), knowledge.notes);
  fill($("glossary"), knowledge.glossary);
}

function characterRow(character) {
  const text = (field, label) => h("td", {}, h("input", { type: "text", dir: "auto", value: character[field], ariaLabel: `${label}: ${character.name}`, onchange: (e) => confirmCharacter(character, { [field]: e.target.value.trim() }) }));
  const gender = h("select", { ariaLabel: `${t("الجنس", "Gender")}: ${character.name}`, onchange: (e) => confirmCharacter(character, { gender: e.target.value }) },
    ...Object.entries(GENDERS).map(([value, names]) => option(value, t(...names))));
  gender.value = character.gender;
  const facts = listed([sourceName(character.source), character.mentions && count(character.mentions, "time"), character.confirmed && character.source !== "user" && t("راجعته أنت", "checked by you")]);
  return h("tr", {},
    h("th", { scope: "row" },
      h("bdi", { textContent: character.name }),
      character.aliases.length > 0 && h("small", {}, h("bdi", { textContent: listed(character.aliases) })),
      h("small", { textContent: facts }),
      character.samples.length > 0 && h("details", {}, h("summary", { textContent: t("أمثلة من النص", "Examples from the text") }), ...character.samples.map((sample) => h("q", { dir: "auto", textContent: sample })))),
    text("arabic_name", t("الاسم بالعربية", "Arabic name")),
    h("td", {}, gender),
    text("role", t("الدور", "Role")),
    h("td", {}, h("button", { type: "button", textContent: t("ليس شخصية", "Not a character"), ariaLabel: `${t("ليس شخصية", "Not a character")}: ${character.name}`, onclick: () => change("dismiss_character", { name: character.name }) })));
}

/* ---------- dialects ---------- */

function renderVoices() {
  const assigned = view.prefs.accent_assignments;
  rebuild($("accents"), ...view.accents.map((accent) => h("label", { className: "choice" },
    h("input", { type: "radio", name: "default-accent", value: accent.id, checked: accent.id === assigned.default_accent_id,
      onchange: () => savePrefs({ accent_assignments: { ...assigned, default_accent_id: accent.id } }) }),
    h("span", {},
      h("b", { dir: "auto", textContent: accentName(accent.id) }),
      h("small", { dir: "auto", textContent: accent.summary }),
      accent.examples[0] && h("q", { lang: "ar", dir: "rtl", textContent: accent.examples[0].target })))));

  const known = Object.fromEntries(view.knowledge.characters.map((c) => [c.name, c]));
  const names = Object.keys(view.characters).sort((a, b) => (known[b]?.mentions ?? 0) - (known[a]?.mentions ?? 0));
  $("voices-empty").hidden = names.length > 0;
  $("voices").hidden = !names.length;
  rebuild($("voices").tBodies[0], ...names.map((name) => {
    const character = known[name];
    const voice = { accent: character?.accent ?? "", groups: (character?.groups ?? []).join(", ") };
    const set = (edit) => change("set_voice", { name, ...voice, ...edit });
    const about = listed([character?.arabic_name, character?.role]);
    return h("tr", {},
      h("th", { scope: "row" }, h("bdi", { textContent: name }), about && h("small", {}, h("bdi", { textContent: about }))),
      h("td", {}, fillAccents(h("select", { ariaLabel: `${t("اللهجة", "Dialect")}: ${name}`, onchange: (e) => set({ accent: e.target.value }) }), voice.accent, t("لهجة المجموعة أو اللعبة", "Group's or game's"))),
      h("td", {}, h("input", { type: "text", dir: "auto", value: voice.groups, ariaLabel: `${t("المجموعات", "Groups")}: ${name}`, onchange: (e) => set({ groups: e.target.value }) })));
  }));

  fillAccents($("group-accent"), $("group-accent").value || view.accents[0]?.id);
  $("groups").replaceChildren(...Object.entries(assigned.group_accent_ids).map(([group, id]) =>
    h("li", {}, h("b", { dir: "auto", textContent: group }), h("span", { textContent: accentName(id) }),
      h("button", { type: "button", textContent: t("حذف", "Remove"), ariaLabel: `${t("حذف", "Remove")}: ${group}`, onclick: () => {
        const { [group]: _, ...rest } = assigned.group_accent_ids;
        savePrefs({ accent_assignments: { ...assigned, group_accent_ids: rest } });
      } }))));
  $("accent-folder").textContent = view.accent_folder;
}

/* ---------- pack and model ---------- */

function renderPack() {
  const { scan, settings } = view;
  const form = $("pack-form");
  $("pack-empty").hidden = Boolean(view.title);
  form.hidden = !view.title;
  if (!view.title) return;
  form.querySelector("[value=project]").disabled = !scan;
  const source = scan && packFrom !== "files" ? "project" : "files";
  form.querySelector(`[value=${source}]`).checked = true;
  $("pack-files").hidden = source !== "files";
  $("file-list").replaceChildren(...[...view.pack_files, ...(view.originals_dir ? [view.originals_dir] : [])].map((path) => h("li", { textContent: path })));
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
  $("key-note").textContent = view.model_key_saved
    ? t("يوجد مفتاح محفوظ لهذا العنوان في مخزن بيانات الاعتماد في ويندوز.", "A key for this address is saved in Windows Credential Manager.")
    : t("لا يوجد مفتاح محفوظ لهذا العنوان.", "No key is saved for this address.");
  $("key-delete").hidden = !view.model_key_saved;
  rebuild($("models"), ...models.map((id) => h("label", { className: "choice" },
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

/** Everything that depends on the line counts or on whether work is running. */
function renderStatus() {
  const { status, scan, title, knowledge, report } = view;
  const { total, passed, waiting, redo, running, paused, stopping } = status;
  $("nav-game").textContent = title || (view.file_mode ? "" : t("لم تُختر بعد", "Not chosen yet"));
  $("nav-text").textContent = total && !view.file_mode ? count(total, "line") : scan ? count(scan.languages.length, "language") : "";
  $("nav-know").textContent = knowledge.characters.length ? count(knowledge.characters.length, "character") : t("اختياري", "Optional");
  $("nav-voices").textContent = accentName(view.prefs.accent_assignments.default_accent_id);
  $("nav-review").textContent = total ? t(`${number(passed)} من ${number(total)}`, `${number(passed)} of ${number(total)}`) : "";
  $("nav-pack").textContent = title && view.settings.release ? t(`الإصدار ${view.settings.release}`, `Release ${view.settings.release}`) : "";
  $("nav-model").textContent = view.prefs.model;
  $("nav-file").textContent = view.source_file?.split(/[\\/]/).pop() ?? "";

  $("review-empty").hidden = total > 0;
  $("review-body").hidden = $("run-bar").hidden = total === 0;
  $("translate").hidden = running;
  $("translate").textContent = waiting ? t(`ترجمة ${count(waiting, "line")}`, `Translate ${count(waiting, "line")}`) : t("لا سطور محددة للترجمة", "No lines left to translate");
  $("redo").hidden = running || review.filter !== "review" || !redo;
  $("redo").textContent = t(`إعادة ترجمة ${count(redo, "line")}`, `Translate ${count(redo, "line")} again`);
  $("check").hidden = running || !passed;
  $("stop").hidden = $("pause").hidden = !running;
  $("stop").textContent = stopping ? t("جارٍ الإيقاف…", "Stopping…") : t("إيقاف", "Stop");
  $("pause").textContent = paused ? t("استئناف الترجمة", "Resume translating") : t("إيقاف مؤقت", "Pause");
  $("export-lines").hidden = !view.file_mode;
  $("review-next").hidden = view.file_mode || running;
  $("saved").textContent = status.save_error ? t("تعذر الحفظ التلقائي", "Autosave failed")
    : view.file_mode ? (status.dirty ? t("غير محفوظ", "Not saved") : "")
    : status.dirty ? t("سيُحفظ خلال ثوانٍ", "Saving in a few seconds") : t("محفوظ", "Saved");

  const rest = total - passed - status.review - status.failed;
  for (const [name, value] of [["passed", passed], ["review", status.review], ["failed", status.failed], ["rest", rest]]) {
    document.querySelector(`#meter .${name}`).style.flexGrow = value;
  }
  const filters = [
    ["all", t("الكل", "All"), total],
    ["untranslated", t("غير مترجم", "Untranslated"), rest + status.failed],
    ["review", t("للمراجعة", "Needs review"), status.review],
    ["done", t("مترجم", "Translated"), passed],
  ];
  if (!$("filters").childElementCount) {
    $("filters").append(...filters.map(([id]) => h("button", { type: "button", onclick: () => setFilter(id) }, h("span"), h("b"))));
  }
  all("button", $("filters")).forEach((button, i) => {
    button.firstChild.textContent = filters[i][1];
    button.lastChild.textContent = number(filters[i][2]);
    button.ariaPressed = String(review.filter === filters[i][0]);
  });

  $("report").hidden = !report || running || reportClosed;
  if (report) {
    const issues = Object.entries(report.issues).map(([issue, n]) => `${issue} (${number(n)})`);
    $("report-text").replaceChildren(
      t(`انتهت الترجمة. من أول مرة: ${number(report.first_try)}، بعد إصلاح تلقائي: ${number(report.repaired)}، تحتاج قرارك: ${number(report.review)}، فشلت: ${number(report.failed)}.`,
        `Translation finished. First try: ${number(report.first_try)}, repaired automatically: ${number(report.repaired)}, need your decision: ${number(report.review)}, failed: ${number(report.failed)}.`),
      ...(issues.length ? [h("small", { textContent: t("مشاكل المسودات الأولى: ", "Problems in first drafts: ") + listed(issues) })] : []));
    $("answer").hidden = !status.review;
    $("answer").textContent = t(`مراجعة ${count(status.review, "line")}`, `Review ${count(status.review, "line")}`);
  }
  renderLog();
  $("keys").textContent = t("Ctrl+Enter اعتماد والتالي، Ctrl+↓ وCtrl+↑ تنقل، F6 خيارات السطر", "Ctrl+Enter accept and next, Ctrl+↓ and Ctrl+↑ move, F6 line options");
  $("select-all").textContent = t(`تحديد النتائج (${number(review.total)})`, `Select results (${number(review.total)})`);

  $("pack-lines").textContent = passed ? t(`${count(passed, "line")}. السطور التي تحتاج مراجعة لا تدخل الحزمة.`, `${count(passed, "line")}. Lines that need review are left out.`) : t("لم يُترجم أي سطر بعد.", "No line is translated yet.");
  $("file-path").textContent = view.source_file ?? "";
  $("file-text").hidden = !view.source_file;
  if (running) {
    const left = count(status.queued, "line");
    say(paused ? t(`الترجمة متوقفة مؤقتاً. بقي ${left}.`, `Translation is paused. ${left} left.`) : t(`جارٍ الترجمة. بقي ${left}.`, `Translating. ${left} left.`), paused ? "done" : "busy");
  }
  sync();
}

/** Enables only what can be used now. */
function sync() {
  const { status } = view;
  const idle = !busy && !status.running;
  all("[data-idle], .game").forEach((button) => (button.disabled = !idle));
  $("import").disabled = !idle || !status.total;
  $("translate").disabled = !idle || !status.waiting;
  $("stop").disabled = $("pause").disabled = status.stopping;
  $("page-back").disabled = review.page === 0;
  $("page-next").disabled = review.page + 1 >= review.pages;
  $("export-lines").disabled = !idle || !status.passed;
  all("#know-body :is(input, select, textarea), #question-list button, #characters button, #voices :is(input, select)").forEach((field) => (field.disabled = busy));
  $("online").disabled = busy || !view.settings.title;
  $("wiki-search").disabled = !idle || !$("wiki-address").value.trim();
  $("group-add").disabled = !$("group-name").value.trim();
  $("add-character").querySelector("button").disabled = busy || !$("new-character").value.trim();
  const fromFiles = $("pack-form").elements.source.value === "files";
  const blocked = fromFiles
    ? view.pack_files.length ? "" : t("اختر الملفات المترجمة أولاً.", "Choose the translated files first.")
    : status.passed ? "" : t("ترجم سطراً واحداً على الأقل أولاً.", "Translate at least one line first.");
  $("pack-blocked").textContent = status.running ? t("انتظر انتهاء الترجمة أو أوقفها.", "Wait for the translation to finish, or stop it.") : blocked;
  all("input, select", $("pack-form")).forEach((field) => {
    if (field.name && field.name !== "source") field.disabled = !idle;
  });
  $("save-pack").disabled = !idle || Boolean(blocked);
  $("upload-pack").disabled = !idle || Boolean(blocked) || !(view.catalog_token_saved || $("catalog-token").value.trim());
  $("key-save").disabled = !$("model-key").value.trim();
  $("analyze-file").disabled = !idle || !/\.json$/i.test(view.source_file ?? "");
  $("export-file").disabled = !idle || !view.source_file;
  review.rows.forEach((row) => row.node && lockRow(row));
}

/* ---------- review ---------- */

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
    h("div", {}, source, h("small", { className: "about" }, h("bdi", { className: "key", dir: "ltr", textContent: entry.key }), h("bdi", { className: "who" }), h("span", { textContent: row.type ? t(...TYPES[row.type]) : "" }))),
    h("span", { className: "state" }),
    h("div", {},
      h("textarea", { dir: "rtl", lang: "ar", spellcheck: false, rows: 1, value: entry.translation, ariaLabel: t("الترجمة", "Translation"), oninput: (e) => editRow(row, { translation: e.target.value }) }),
      h("div", { className: "note" }, h("p", { dir: "auto" }),
        h("button", { type: "button", className: "accept", textContent: t("اعتماد", "Accept"), onclick: () => accept(row) }))));
  row.node.addEventListener("focusin", () => activate(row));
  row.node.addEventListener("click", () => activate(row));
  updateRow(row);
  return row.node;
}

function updateRow(row) {
  const { entry, node } = row;
  node.dataset.state = entry.status;
  node.querySelector(".state").textContent = t(...STATES[entry.status]);
  node.querySelector(".who").textContent = entry.character;
  node.querySelector(".note p").textContent = entry.status === "Failed"
    ? t("لم يرد خادم النموذج على هذا السطر. التفاصيل في سجل العمل.", "The model server gave no answer for this line. See the work log.")
    : row.problem;
  node.querySelector(".accept").hidden = !(entry.status === "NeedsReview" && entry.translation.trim());
  node.querySelector("[type=checkbox]").checked = entry.selected;
  fill(node.querySelector("textarea"), entry.translation);
  lockRow(row);
}

function lockRow(row) {
  const locked = busy || row.locked;
  row.node.classList.toggle("locked", row.locked);
  row.node.querySelector("textarea").readOnly = locked;
  row.node.querySelector("[type=checkbox]").disabled = row.node.querySelector(".accept").disabled = locked;
}

function activate(row) {
  if (row && review.active === row) return;
  review.active?.node.classList.remove("active");
  review.active = row;
  $("line-tools").classList.toggle("off", !row);
  $("line-character").disabled = $("line-accent").disabled = !row;
  $("line-character").value = row?.entry.character ?? "";
  $("line-file").textContent = row?.entry.file ?? "";
  if (!row) return $("line-accent").replaceChildren();
  row.node.classList.add("active");
  fillAccents($("line-accent"), row.entry.accent_override, t("لهجة الشخصية أو اللعبة", "Character's or game's"));
}

async function editRow(row, edit) {
  try {
    const result = await invoke("edit_row", { index: row.index, edit });
    // A newer keystroke is already on its way; its own answer will follow.
    if ("translation" in edit && row.node.querySelector("textarea").value !== edit.translation) return;
    Object.assign(row, result.row);
    view.status = result.status;
    updateRow(row);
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
    if (row.entry.status !== "Passed") return say(t("أصلح الرموز المظللة أولاً، ثم اعتمد السطر.", "Fix the highlighted parts first, then accept the line."));
  }
  activate(row);
  step(1);
}

async function loadRows({ page = review.page, after = null, focus = null } = {}) {
  const result = await invoke("rows", { filter: review.filter, search: $("search").value, page, after });
  activate(null);
  Object.assign(review, result);
  $("lines").replaceChildren(...review.rows.map(rowNode));
  if (!review.rows.length) {
    $("lines").append(h("p", { className: "empty", textContent: review.filter === "review" && !$("search").value
      ? t("لا شيء يحتاج مراجعتك الآن.", "Nothing needs your review right now.")
      : t("لا توجد سطور مطابقة. غيّر البحث أو اختر عرضاً آخر.", "No lines match. Change the search or choose another view.") }));
  }
  $("lines").scrollTop = 0;
  $("page-number").max = review.pages;
  $("page-number").value = review.page + 1;
  $("page-count").textContent = t(`من ${number(review.pages)}`, `of ${number(review.pages)}`);
  renderStatus();
  if (focus === "last") focusRow(review.rows.at(-1));
  if (focus === "next") focusRow(review.rows.find((row) => row.index > (after ?? -1)) ?? review.rows.at(-1));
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
  names: ["أسماء الشخصيات", "Character names"], places: ["أسماء الأماكن", "Place names"], controls: ["أزرار التحكم", "Controls"],
  system: ["الأونلاين والشكر", "Online and credits"], technical: ["رموز تقنية", "Technical codes"],
};

function renderTypes() {
  $("types").replaceChildren(h("strong", { textContent: t("ما الذي يُترجم؟", "What to translate?") }), ...view.types.map((type) => {
    const box = h("input", { type: "checkbox", checked: type.selected === type.total, indeterminate: type.selected > 0 && type.selected < type.total, disabled: view.status.running,
      onchange: async (e) => { await change("select_type", { id: type.id, selected: e.target.checked }); await loadRows(); } });
    return h("label", {}, box, h("span", { textContent: t(...TYPES[type.id]) }), h("small", { textContent: `${type.selected}/${type.total}` }));
  }));
}

function setFilter(filter, focus) {
  review.filter = filter;
  return loadRows({ page: 0, focus });
}

function selectResults(selected) {
  run("", t("تعذر تغيير التحديد", "The selection could not be changed"), async () => {
    await invoke("select_rows", { filter: review.filter, search: $("search").value, selected });
    await loadRows();
  });
}

function translateLines(redo) {
  return run("", t("تعذر بدء الترجمة", "Translation could not start"), async () => {
    reportClosed = false;
    await invoke("start_translation", { review: redo });
    await loadRows();
  });
}

async function checkTranslations() {
  let damaged = 0;
  await run(t("جارٍ فحص الترجمات…", "Checking the translations…"), t("تعذر فحص الترجمات", "The translations could not be checked"), async () => {
    damaged = await invoke("check_translations");
    if (!damaged) say(t("كل الترجمات سليمة.", "All translations are sound."));
  });
  if (!damaged) return;
  await setFilter("review", "next");
  const text = t(`عدد السطور التي فيها مشاكل: ${number(damaged)}. نقلناها إلى «للمراجعة». هل يصلحها النموذج الآن؟`, `Lines with problems: ${number(damaged)}. They are now under “Needs review”. Should the model repair them now?`);
  if (await ask(text, t("إصلاحها بالنموذج", "Repair with the model"), t("سأراجعها بنفسي", "I will review them"))) translateLines(true);
}

/** Keeps counts, autosave state and visible lines fresh while work goes on. */
async function poll() {
  const before = view.status;
  const status = await invoke("status");
  if (busy) {
    view.status = { ...view.status, log: status.log };
    return renderLog();
  }
  view.status = status;
  if (before.running) {
    const fresh = await invoke("rows_at", { indices: review.rows.filter((row) => row.locked).map((row) => row.index) });
    for (const data of fresh) {
      const row = review.rows.find((r) => r.index === data.index);
      if (row?.locked) updateRow(Object.assign(row, data));
    }
  }
  if (before.running && !status.running) {
    say(t("انتهت الترجمة.", "Translation finished."));
    await refreshView();
    if (status.failed) showError(t("بعض السطور لم تُترجم", "Some lines were not translated"), status.log.slice(-20).join("\n"));
  }
  if (status.save_error && !before.save_error) showError(t("تعذر حفظ المشروع", "The project could not be saved"), status.save_error);
  if (JSON.stringify(before) !== JSON.stringify(status)) renderStatus();
}

/* ---------- actions ---------- */

async function openGame(path) {
  if (busy || !(await keepFile())) return;
  packFrom = askWiki = null;
  review.filter = "all";
  review.page = 0;
  $("search").value = "";
  Object.assign(view, { scan: null, title: "", status: { ...view.status, total: 0 } });
  current = "text";
  const work = run(t("جارٍ قراءة ملفات اللعبة…", "Reading the game's files…"), t("تعذر فتح هذه اللعبة", "This game could not be opened"), async () => {
    view = await invoke("open_game", { path });
    say(t(`لغات اللعبة: ${number(view.scan.languages.length)}.`, `Languages found: ${number(view.scan.languages.length)}.`));
  });
  render();
  await work;
}

async function extract() {
  const language = chosenLanguage();
  const replaces = view.status.passed > 0 && language !== view.settings.source_lang;
  if (replaces && !(await ask(t("تغيير اللغة المصدر يستبدل سطور المشروع، وستفقد ترجمتها.", "Changing the source language replaces the project's lines, and their translation is lost."), t("استبدال السطور", "Replace the lines")))) return;
  run(t("جارٍ استخراج النصوص…", "Extracting the text…"), t("تعذر استخراج النصوص", "The text could not be extracted"), async () => {
    view = await invoke("extract_text", { language });
    review.page = 0;
    const { total, waiting } = view.status;
    say(t(`عدد السطور: ${number(total)}. الجاهز للترجمة: ${number(waiting)}.`, `Lines found: ${number(total)}. Ready to translate: ${number(waiting)}.`));
  });
}

function importTranslation() {
  run(t("اختر ملف الترجمة…", "Choose the translation file…"), t("تعذر استيراد الترجمة", "The translation could not be imported"), async () => {
    const counts = await invoke("import_translations");
    if (counts) say(t(`سطور مترجمة: ${number(counts[0])}. للمراجعة: ${number(counts[1])}.`, `Translated lines: ${number(counts[0])}. Need review: ${number(counts[1])}.`));
  });
}

function discover() {
  askWiki = null;
  $("know-log").open = true;
  run(t("جارٍ التعرّف على اللعبة…", "Getting to know the game…"), t("تعذر التعرّف على اللعبة", "The game could not be looked up"), async () => {
    view = await invoke("discover_game");
    const { characters, places } = view.knowledge;
    say(t(`الشخصيات: ${number(characters.length)}. الأماكن والأسماء الأخرى: ${number(places.length)}.`, `Characters: ${number(characters.length)}. Places and other names: ${number(places.length)}.`));
  }).then(() => {
    $("know-log").open = false;
    if (view.wiki_missing) $("wiki-address").focus();
  });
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

function packAction(busyText, failText, action) {
  run(busyText, failText, () => action($("pack-form").elements.source.value === "files"));
}

function exportFile() {
  run(t("اختر مكان الحفظ…", "Choose where to save…"), t("تعذر حفظ الملف", "The file could not be saved"), async () => {
    const saved = await invoke("export_file", { text: $("file-text").value });
    if (!saved) return;
    $("file-text").value = saved[1];
    say(t("حُفظ الملف:", "File saved:"), "done", saved[0]);
  });
}

const on = (id, event, handler) => $(id).addEventListener(event, handler);

function connect() {
  all("[data-page]").forEach((button) => button.addEventListener("click", () => go(button.dataset.page)));
  all("[data-go]").forEach((button) => button.addEventListener("click", () => go(button.dataset.go)));
  all("main form").forEach((form) => form.addEventListener("submit", (e) => e.preventDefault()));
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
  on("extract", "click", extract);
  on("import", "click", importTranslation);

  on("online", "change", (e) => savePrefs({ online: e.target.checked }));
  on("discover", "click", discover);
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
  on("open-wiki", "click", () => invoke("open_wiki").catch((error) => showError(t("تعذر فتح الصفحة", "The page could not be opened"), String(error))));
  on("new-character", "input", sync);
  on("add-character", "submit", () => {
    const name = $("new-character").value.trim();
    if (!name) return;
    $("new-character").value = "";
    const known = view.knowledge.characters.find((c) => c.name.toLowerCase() === name.toLowerCase());
    confirmCharacter(known ?? { name, source: "user" });
  });
  on("notes", "change", saveNotes);
  on("glossary", "change", saveNotes);

  on("group-name", "input", sync);
  on("group-form", "submit", () => {
    const group = $("group-name").value.trim();
    if (!group) return;
    const assigned = view.prefs.accent_assignments;
    $("group-name").value = "";
    savePrefs({ accent_assignments: { ...assigned, group_accent_ids: { ...assigned.group_accent_ids, [group]: $("group-accent").value } } });
  });
  on("reload-accents", "click", async () => {
    await change("reload_accents");
    say(t("أُعيد تحميل ملفات اللهجات.", "Dialect files reloaded."));
  });

  on("translate", "click", () => translateLines(false));
  on("redo", "click", () => translateLines(true));
  on("check", "click", checkTranslations);
  on("pause", "click", async () => {
    await invoke("pause_translation", { paused: !view.status.paused });
    await poll();
  });
  on("stop", "click", async () => {
    await invoke("stop_translation");
    await poll();
  });
  on("answer", "click", () => setFilter("review", "next"));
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
  document.addEventListener("keydown", (e) => {
    if (current !== "review" || !view.status.total || $("ask").open) return;
    if (e.ctrlKey && e.code === "KeyF") $("search").focus();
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
    const path = await invoke("save_pack", { fromFiles });
    if (path) say(t("حُفظت الحزمة:", "Pack saved:"), "done", path);
    else say(t("لم تُحفظ الحزمة.", "The pack was not saved."));
  }));
  on("upload-pack", "click", () => packAction(t("جارٍ بناء الحزمة ورفعها…", "Building and uploading the pack…"), t("تعذر رفع الحزمة", "The pack could not be uploaded"), async (fromFiles) => {
    const pack = await invoke("upload_pack", { fromFiles, token: $("catalog-token").value });
    $("catalog-token").value = "";
    say(t(`رُفعت الحزمة. رقم النسخة ${pack.latest_version} من ${pack.title}.`, `Pack uploaded: version ${pack.latest_version} of ${pack.title}.`));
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
  on("key-delete", "click", () => saveKey("", t("حُذف المفتاح.", "Key deleted.")));
  on("find-models", "click", () => run(t("جارٍ سؤال خادم النماذج…", "Asking the model server…"), t("تعذر الوصول إلى خادم النماذج", "The model server could not be reached"), async () => {
    models = await invoke("find_models");
    say(t(`عدد النماذج: ${number(models.length)}.`, `Models found: ${number(models.length)}.`));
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
      review.page = 0;
      current = "review";
      await loadRows();
    });
  });
  on("export-file", "click", exportFile);
}

async function start() {
  view = await invoke("state");
  $("file-text").value = await invoke("file_text");
  if (view.scan) current = "text";
  connect();
  render();
  setInterval(() => poll().catch(() => {}), 1000);
  try {
    games = await invoke("list_games");
  } catch (error) {
    games = [];
    showError(t("تعذر البحث عن الألعاب", "Looking for games failed"), String(error));
  }
  render();
}
start();
