"use strict";
// Game text is untrusted: it only ever reaches the page as text nodes and field values.
const { invoke } = window.__TAURI__.core;
const $ = (id) => document.getElementById(id);
const all = (selector, root = document) => [...root.querySelectorAll(selector)];

let view = null;
let games = null;
let busy = false;
let busyText = "";
let polling = false;
let searching = false;
let current = "projects";
let castTab = "cast";
let dialectTab = "rules";
let pickedChar = "";
let selectedDialectId = "";
let dialectDraft = null;
let dialectDirty = false;
let selectedProviderId = "";
let showGamePicker = false;
let showSingleFile = false;
let packFrom = null;
let reportClosed = false;
let sysWarningDismissed = "";
let askWiki = null;
let toastTimer = null;
let hintFor = null;
let nextAction = null;
let dialectModalMode = "create"; // "create" | "duplicate"
let installStatus = null;
let lastInstallMsg = null; // { ok: bool, text: string }
let lastUploadInfo = null; // { pack: PackSummary, liveUrl: string }
let installStatusSeq = 0;
let translationMode = null; // null | "external" | "studio"
let agentPackStatus = null;
let agentPackStatusSeq = 0;
let lastAgentExport = null;
let lastAgentImport = null;

const review = { filter: "all", speaker: "", page: 0, pages: 1, rows: [], total: 0, active: null };
const editTimers = new Map();

/* ---------- Language, Formatting & Safe DOM Helpers ---------- */

const isEnglish = () => (view?.prefs?.ui_lang || "ar").toLowerCase() === "en";
const t = (ar, en) => (isEnglish() ? en : ar);
const number = (n) => Number(n ?? 0).toLocaleString("en-US");
const iso = (text) => `\u2068${text}\u2069`;

const NOUNS = {
  line: [["سطر واحد", "سطران", "سطور", "سطراً", "سطر"], ["line", "lines"]],
  file: [["ملف واحد", "ملفان", "ملفات", "ملفاً", "ملف"], ["file", "files"]],
  character: [["شخصية واحدة", "شخصيتان", "شخصيات", "شخصية", "شخصية"], ["character", "characters"]],
  time: [["مرة واحدة", "مرتين", "مرات", "مرة", "مرة"], ["time", "times"]],
};
const OBJECT_DUAL = { line: "سطرين", file: "ملفين", character: "شخصيتين", time: "مرتين" };

function count(n, noun, object = false) {
  const [ar, en] = NOUNS[noun];
  if (isEnglish()) return `${number(n)} ${en[n === 1 ? 0 : 1]}`;
  if (n === 2 && object) return OBJECT_DUAL[noun];
  if (n === 1 || n === 2) return ar[n - 1];
  const form = { few: 2, many: 3 }[new Intl.PluralRules("ar").select(n)] ?? 4;
  return `${number(n)} ${ar[form]}`;
}

function h(tag, props = {}, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children.filter((c) => c != null && c !== false && c !== ""));
  return node;
}
const ltr = (text, cls = "") => h("bdi", { dir: "ltr", className: cls, textContent: `\u2066${text ?? ""}\u2069` });
const fracNode = (a, b, extraCls = "") => ltr(`${number(a)} / ${number(b)}`, `mono-num frac ${extraCls}`.trim());
const option = (value, textContent) => h("option", { value, textContent });
const btn = (textContent, onclick, props = {}) => h("button", { type: "button", className: "btn sm", textContent, onclick, ...props });
const listed = (items) => items.filter(Boolean).join(t("، ", ", "));
const same = (a, b) => (a || "").trim().toLowerCase() === (b || "").trim().toLowerCase();
const clamp = (value, least, most) => Math.min(most, Math.max(least, Math.trunc(Number(value)) || least));

function fill(field, value) {
  if (field && document.activeElement !== field) field.value = value ?? "";
}

function setText(node, text) {
  if (node && node.textContent !== text) node.textContent = text;
}

const fieldKey = (node) => node.id || node.ariaLabel || `${node.tagName} ${node.value || node.textContent}`;
function rebuild(box, ...nodes) {
  const fields = () => all("input, select, button, textarea, summary", box);
  const before = document.activeElement;
  const at = fields().indexOf(before);
  const key = at < 0 ? "" : fieldKey(before);
  const typed = at >= 0 && /^(text|textarea|search)$/.test(before.type) ? before.value : null;
  const top = box.scrollTop;
  box.replaceChildren(...nodes.filter(Boolean));
  box.scrollTop = top;
  if (at < 0) return;
  const after = fields().find((n) => fieldKey(n) === key);
  const target = after ?? fields()[Math.min(at, fields().length - 1)];
  if (!target) return;
  if (after && typed !== null) after.value = typed;
  target.focus({ preventScroll: true });
}

/* ---------- Provider / Role Helpers ---------- */

const translationOnly = (model) => (model || "").toLowerCase().includes("riva-translate");
const providerById = (id) => (view?.prefs?.providers ?? []).find((p) => p.id === id) || null;
const translatorTarget = () => view?.prefs?.roles?.translator ?? { provider_id: "", model: "" };
const activeTranslatorProvider = () => providerById(translatorTarget().provider_id);
const activeTranslatorModel = () => (translatorTarget().model || "").trim();

function effectiveFixerModel() {
  const roles = view?.prefs?.roles;
  if (!roles) return "";
  if (roles.fixer && roles.fixer.model?.trim()) return roles.fixer.model.trim();
  const tr = activeTranslatorModel();
  return tr && !translationOnly(tr) ? tr : "";
}

function effectiveDirectorModel() {
  const roles = view?.prefs?.roles;
  if (!roles) return "";
  if (roles.director && roles.director.model?.trim()) return roles.director.model.trim();
  return activeTranslatorModel();
}

/* ---------- Dialects Helpers ---------- */

const ENGLISH_DIALECTS = {
  egyptian_cairene: "Plain Egyptian",
  egyptian_street: "Egyptian Street",
  egyptian_warm: "Warm Egyptian (Elders)",
  alexandrian: "Alexandrian",
  saidi: "Upper Egyptian (Saidi)",
  levantine: "Cheerful Levantine",
  gulf: "Gulf Arabic",
  maghrebi_light: "Light Maghrebi",
  modern_standard: "Modern Standard Arabic",
  refined_arabic: "Refined Arabic",
  direct_arabic: "Direct, Forceful Arabic",
  classical_dramatic: "Dramatic Classical Arabic",
};

function accentList() {
  return view?.accents ?? [];
}

function accentLibraryItems() {
  return view?.accents_library?.accents ?? accentList().map((p) => ({
    profile: p, is_bundled: true, is_custom: false, is_modified: false, validation_issues: [],
  }));
}

function accentName(id) {
  const accent = accentList().find((a) => a.id === id);
  if (!accent) return t("غير محددة", "Not set");
  if (!isEnglish() || !/[^\x00-\x7f]/.test(accent.name)) return accent.name;
  return ENGLISH_DIALECTS[id] ?? id.replaceAll("_", " ").replace(/^./, (c) => c.toUpperCase());
}

function toned(node, id) {
  const at = accentList().findIndex((a) => a.id === id);
  if (at < 0) delete node.dataset.tone;
  else node.dataset.tone = String(at % 10);
  return node;
}

const tag = (id) => toned(h("span", { className: "tag", textContent: accentName(id) }), id);

function fillAccents(select, value, inherited) {
  select.replaceChildren(
    ...(inherited ? [option("", inherited)] : []),
    ...accentList().map((a) => option(a.id, accentName(a.id))),
  );
  select.value = value ?? "";
  return select;
}

function priorityList(assigned) {
  const valid = (assigned?.priority ?? []).filter((s) => ["character", "group", "place"].includes(s));
  for (const s of ["character", "group", "place"]) {
    if (!valid.includes(s)) valid.push(s);
  }
  return valid;
}

function effectiveAccent(character, assigned) {
  const groups = assigned?.group_accent_ids ?? {};
  const places = assigned?.place_accent_ids ?? {};
  for (const scope of priorityList(assigned)) {
    if (scope === "character" && character?.accent) {
      return { id: character.accent, from: t("لهجة خاصة بالشخصية", "Character's own dialect") };
    }
    if (scope === "group") {
      for (const g of character?.groups ?? []) {
        const id = groups[g] || groups[g.toLowerCase()];
        if (id) return { id, from: t(`من مجموعة ${iso(g)}`, `From group ${g}`) };
      }
    }
    if (scope === "place" && character?.place) {
      const id = places[character.place] || places[character.place.toLowerCase()];
      if (id) return { id, from: t(`من مكان ${iso(character.place)}`, `From place ${character.place}`) };
    }
  }
  return { id: assigned?.default_accent_id ?? "", from: t("لهجة اللعبة الافتراضية", "Game default dialect") };
}

/* ---------- Toast, Errors, Hints & Dialogs ---------- */

function say(text, detail = "") {
  hintFor = null;
  const el = $("toast");
  clearTimeout(toastTimer);
  if (!text && !detail) {
    el.hidden = true;
    el.replaceChildren();
    return;
  }
  el.replaceChildren(...(text ? [h("span", { textContent: text })] : []), ...(detail ? [ltr(detail, "path")] : []));
  el.hidden = false;
  toastTimer = setTimeout(() => { el.hidden = true; }, 5000);
}

// Accurate error hints: avoids bare \b429\b false positives, handles TIMED_OUT & CONTENT_FILTERED.
const HINTS = [
  [/restore the original files first/i, "في هذه اللعبة ترجمة مثبتة. اضغط «استعادة الملفات الأصلية» من صفحة المشاريع أو النشر أولاً.", "A translation is installed in this game. Click Restore original files on the Projects or Publish page first."],
  [/changed since install/i, "تغيّرت ملفات اللعبة بعد التثبيت. اضغط «استعادة الملفات الأصلية» ثم ثبّت من جديد.", "Game files changed after installation. Click Restore original files, then install again."],
  [/original backup|backup exists without journal|already matches translation/i, "النسخ الأصلية المحفوظة غير موثوقة. تحقق من ملفات اللعبة في المتجر ثم استخدم «إعادة ضبط سجل التثبيت».", "Saved original backups cannot be verified. Verify game files in your store, then Reset install record."],
  [/executables|unsafe pack path|disallowed pack file|malware|magic|forbidden|symlink|zip bomb|compression ratio|nested archive|encrypted|unmanifested|blocked/i, "رُفضت الحزمة لأنها فشلت في فحص الأمان.", "The pack was refused by anti-malware security validation."],
  [/no model is loaded/i, "لا يوجد نموذج محمّل في LM Studio. حمّل نموذجاً هناك ثم اضغط «جلب النماذج».", "No model is loaded in LM Studio. Load one there, then click Fetch models."],
  [/choose an agent|choose a director|this model only translates/i, "نموذج الترجمة المختار يترجم فقط. عيّن نموذج «المخرج» في صفحة المزوّدات والنماذج.", "This translation model only translates. Assign a Director model on the Providers & Models page."],
  [/(?:HTTP\s*|status\s*|error\s*)429\b|too many requests|rate limit/i, "الخادم يرفض كثرة الطلبات (429). قلّل حد الطلبات في الدقيقة (RPM) أو أضف مفاتيح API للتناوب.", "The provider rate-limited requests (HTTP 429). Lower RPM or add more API keys for rotation."],
  [/CONTENT_FILTERED|content filter|safety/i, "حجب مزوّد النموذج هذا السطر بسبب مرشح المحتوى. راجع السطر يدوياً أو استخدم نموذجاً آخر.", "The provider blocked this line via its content filter. Review manually or use another model."],
  [/did not answer in time|TIMED_OUT|timed out/i, "تأخر رد الخادم عن المهلة المحددة. زِد مهلة الرد في «الضبط» أو قلّل عدد السطور في الطلب.", "The server did not answer in time. Increase Timeout in Tuning or reduce Lines per request."],
  [/choose a translation model/i, "اختر نموذج ترجمة من صفحة «النماذج» أولاً.", "Choose a translation model on the Models page first."],
  [/no selected line is waiting/i, "لا توجد سطور محددة تنتظر الترجمة.", "No selected lines are waiting for translation."],
  [/this line is being translated/i, "السطر قيد الترجمة الآن. انتظر حتى ينتهي.", "This line is currently being translated. Wait until it finishes."],
  [/no translatable lines/i, "لم يُعثر على سطور قابلة للترجمة في هذا الملف.", "No translatable lines were found in this file."],
  [/unsupported text format|choose a JSON, CSV/i, "صيغة الملف غير مدعومة. الصيغ المدعومة: JSON وCSV وPO وXML وINI وLANG.", "Unsupported format. Use JSON, CSV, PO, XML, INI, or LANG."],
  [/dialect file is missing/i, "ملف اللهجة المختارة غير موجود. راجع «مكتبة اللهجات».", "The selected dialect file is missing. Check the Dialect Library."],
  [/under a different name/i, "هذا هو الملف الأصلي. احفظ النسخة المترجمة باسم مختلف.", "That is the original file. Save the translated copy under a different name."],
  [/choose a game first/i, "اختر لعبة من «المشاريع» أولاً.", "Choose a game in Projects first."],
  [/no supported translation files|without loose text|no text was found/i, "لم نجد نصوصاً مدعومة في هذا المجلد. تأكد أنك اخترت مجلد اللعبة الرئيسي.", "No supported text was found in this folder. Verify you picked the game's main folder."],
  [/saved project is damaged/i, "ملف المشروع المحفوظ تالف وتم الإبقاء عليه دون تعديل لتتمكن من استعادته.", "The saved project file is damaged and was left untouched for recovery."],
  [/no line has passed/i, "ترجم سطراً واحداً على الأقل قبل بناء الحزمة.", "Translate at least one line before building a pack."],
  [/\b(?:HTTP\s*|status\s*)?40[13]\b|token is required|unauthorized|invalid api key/i, "رفض الخادم الدخول (401/403). تحقق من مفتاح API أو رمز النشر.", "Authentication failed (401/403). Verify your API key or publish token."],
  [/error sending request|unreachable|connection refused/i, "تعذر الاتصال بالخادم. تأكد من تشغيله وصحة العنوان (Base URL).", "Could not reach the server. Check that it is running and the Base URL is correct."],
  [/inside a game folder/i, "لا يكتب البرنامج داخل مجلدات الألعاب. اختر مجلداً آخر للحفظ.", "The studio never writes inside game folders. Choose another output folder."],
  [/another operation|being translated/i, "انتظر انتهاء العملية الجارية ثم حاول مجدداً.", "Wait for the active operation to finish, then try again."],
];

function showError(title, detail) {
  const msg = String(detail ?? "");
  const hint = HINTS.find(([pattern]) => pattern.test(msg));
  $("error-title").textContent = title;
  $("error-hint").textContent = hint ? t(hint[1], hint[2]) : t("افتح التفاصيل التقنية لمعرفة السبب.", "Expand technical details for more information.");
  $("error-detail").textContent = msg;
  $("error-more").hidden = $("error-copy").hidden = !msg;
  $("error").hidden = false;
  say("");
}

async function run(text, failText, operation) {
  if (busy) return;
  busy = true;
  busyText = text;
  $("error").hidden = true;
  if (text) say(text);
  renderStatus();
  try {
    return await operation();
  } catch (error) {
    if (String(error) === "stopped by the user") say(t("تم إيقاف العملية.", "Operation stopped."));
    else showError(failText, String(error));
  } finally {
    busy = false;
    busyText = "";
    await refreshView();
    if (current === "translate") await loadRows();
  }
}

async function refreshView() {
  view = await invoke("state");
  render();
}

async function change(command, args) {
  try {
    view = await invoke(command, args);
    render();
    return true;
  } catch (error) {
    showError(t("تعذر حفظ التغيير", "Could not save change"), String(error));
    return false;
  }
}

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
  ask(
    t("لم تحفظ الملف المترجم بعد، وستفقد ترجمته إذا أكملت.", "The translated file is not saved yet. Its translation will be lost if you continue."),
    t("المتابعة بدون حفظ", "Continue without saving"),
  );

const quietly = (command, args) =>
  invoke(command, args)
    .catch((error) => showError(t("تعذر تنفيذ الأمر", "Command failed"), String(error)))
    .then(() => pollOnce());

/* ---------- Navigation, Theme & Localization ---------- */

function go(page) {
  current = page;
  if (page === "agent-pack") translationMode = "external";
  else if (page === "translate" && !translationMode) translationMode = "studio";
  render();
  if (page === "translate" && view.status.total > 0) loadRows();
  if ((page === "projects" || page === "publish") && view?.title && !view.file_mode) {
    refreshInstallStatus();
  }
  if ((page === "projects" || page === "agent-pack") && (view?.title || view?.file_mode)) {
    refreshAgentPackStatus();
  }
  document.querySelector(`#page-${page} h1:not([hidden])`)?.focus();
}

function applyThemeAndLang() {
  const theme = view.prefs.theme === "light" ? "light" : "dark";
  document.documentElement.dataset.theme = theme;
  $("icon-sun").hidden = theme === "light";
  $("icon-moon").hidden = theme === "dark";

  const en = isEnglish();
  const lang = en ? "en" : "ar";
  document.documentElement.lang = lang;
  document.documentElement.dir = en ? "ltr" : "rtl";

  for (const [suffix, apply] of [
    ["", (n, txt) => (n.textContent = txt)],
    ["-label", (n, txt) => n.setAttribute("aria-label", txt)],
    ["-hint", (n, txt) => (n.placeholder = txt)],
  ]) {
    all(`[data-${lang}${suffix}]`).forEach((n) => apply(n, n.getAttribute(`data-${lang}${suffix}`)));
  }
  $("lang-toggle").textContent = en ? "عربي" : "EN";
}

function render() {
  if (!view) return;
  applyThemeAndLang();

  all(".page").forEach((p) => (p.hidden = p.id !== `page-${current}`));
  all("#rail-nav .rail-btn").forEach((b) => {
    if (b.dataset.page === current) b.setAttribute("aria-current", "page");
    else b.removeAttribute("aria-current");
  });

  $("character-names").replaceChildren(...Object.keys(view.characters || {}).map((name) => option(name, name)));

  renderProjects();
  renderCast();
  renderTypes();
  renderAgentPack();
  renderDialectLibrary();
  renderProviders();
  renderPublish();
  renderStatus();
}

/* ---------- Topbar, System Warnings & Live Status ---------- */

function nextStep() {
  const { status, scan, title, knowledge, unclear, file_mode } = view;
  if (busy || status.running || status.discovering) return null;
  if (!status.total) {
    if (!title) return null;
    if (translationMode === "external" && current !== "agent-pack") {
      return [t("فتح حزمة الوكيل", "Open Agent Pack"), () => openExternalAgentMode()];
    }
    return scan ? [t("استخراج النصوص", "Extract text"), () => { go("projects"); extract(); }] : null;
  }
  if (translationMode === "external") {
    if (status.waiting && current !== "agent-pack") {
      return [t("متابعة حزمة الوكيل", "Continue Agent Pack"), () => openExternalAgentMode()];
    }
    if (status.review && current !== "translate") {
      return [t(`مراجعة ${number(status.review)}`, `Review ${number(status.review)}`), () => { current = "translate"; review.speaker = ""; $("search").value = ""; render(); setFilter("review", "next"); }];
    }
    if (status.passed && !file_mode && current !== "publish") {
      return [t("بناء الحزمة", "Publish pack"), () => go("publish")];
    }
    return null;
  }
  if (!activeTranslatorModel()) return [t("اختر نموذجاً", "Set up model"), () => go("providers")];
  if (!knowledge.characters.length && !file_mode && current !== "cast") {
    return [t("تعرّف على الشخصيات", "Discover cast"), () => { go("cast"); discover(); }];
  }
  if (unclear.length && !status.passed && current !== "cast") {
    return [t(`تحديد الجنس (${number(unclear.length)})`, `Set gender (${number(unclear.length)})`), () => { castTab = "cast"; $("cast-filter").value = "ask"; go("cast"); }];
  }
  if (status.waiting && current !== "translate") {
    return [t(`ترجمة ${count(status.waiting, "line", true)}`, `Translate ${number(status.waiting)}`), () => { go("translate"); translateLines(false); }];
  }
  if (status.review && current !== "translate") {
    return [t(`مراجعة ${number(status.review)}`, `Review ${number(status.review)}`), () => { current = "translate"; review.speaker = ""; $("search").value = ""; render(); setFilter("review", "next"); }];
  }
  if (status.passed && !file_mode && current !== "publish") {
    return [t("بناء الحزمة", "Publish pack"), () => go("publish")];
  }
  return null;
}

function updateMeters(status) {
  const total = status.total || 0;
  const passed = status.passed || 0;
  const rev = status.review || 0;
  const failed = status.failed || 0;
  const rest = Math.max(0, total - passed - rev - failed);
  for (const id of ["top-meter", "proj-meter", "meter"]) {
    const el = $(id);
    if (!el) continue;
    for (const [cls, val] of [["passed", passed], ["review", rev], ["failed", failed], ["rest", rest]]) {
      const bar = el.querySelector(`.${cls}`);
      if (bar) bar.style.flexGrow = val;
    }
  }
}

function renderTopAndCounters() {
  const { status, title, file_mode } = view;
  const total = status.total || 0;
  const passed = status.passed || 0;

  $("tb-game-name").textContent = title || (file_mode ? t("ملف واحد", "Single file") : t("اختر لعبة", "No game open"));
  $("tb-game-dot").classList.toggle("on", Boolean(title || file_mode));

  const showModeSwitch = Boolean((title && (view.scan || total > 0)) || (file_mode && total > 0));
  $("tb-mode-switcher").hidden = !showModeSwitch;
  if (showModeSwitch) {
    const activeMode = current === "agent-pack" ? "external" : (translationMode || (current === "translate" ? "studio" : null));
    $("tb-mode-external").setAttribute("aria-pressed", String(activeMode === "external"));
    $("tb-mode-studio").setAttribute("aria-pressed", String(activeMode === "studio"));
  }

  $("tb-progress").hidden = total === 0;
  $("tb-counts").className = "mono-num frac";
  setText($("tb-counts"), `\u2066${number(passed)} / ${number(total)}\u2069`);
  updateMeters(status);

  const savedText = status.save_error ? t("تعذر الحفظ", "Save failed")
    : file_mode ? (status.dirty ? t("غير محفوظ", "Unsaved") : "")
    : status.dirty ? t("جارٍ الحفظ…", "Saving…") : (total ? t("محفوظ", "Saved") : "");
  setText($("tb-saved"), savedText);

  const trModel = activeTranslatorModel();
  $("tb-model-name").textContent = trModel || t("اختر نموذجاً", "Select model");
  $("tb-model-dot").className = `status-dot ${trModel ? "on" : "warn"}`;
  $("rail-model-dot").classList.toggle("on", Boolean(trModel));

  // Rail badges
  const unclearCount = (view.unclear || []).length;
  $("badge-cast").hidden = !(unclearCount > 0 || isSearching());
  $("badge-cast").textContent = isSearching() ? "…" : number(unclearCount);

  $("badge-review").hidden = !(status.review > 0);
  $("badge-review").textContent = number(status.review);

  $("badge-agent-pack").hidden = !(agentPackStatus?.exists || lastAgentExport);

  const brokenCount = (view.accents_library?.broken_files || []).length;
  $("badge-dialects").hidden = brokenCount === 0;
  $("badge-dialects").textContent = number(brokenCount);

  // Contextual primary CTA in topbar (replaces old 49px #next banner!)
  const nxt = nextStep();
  $("tb-next-cta").hidden = !nxt;
  if (nxt) {
    [$("tb-next-cta").textContent, nextAction] = nxt;
  }

  // System warning banner (keyring / settings / autosave)
  const warnings = [status.keyring_error, status.settings_warning, status.save_error].filter(Boolean);
  const warnText = warnings.join(" · ");
  if (warnText && warnText !== sysWarningDismissed) {
    $("sys-warning-text").textContent = warnText;
    $("sys-warning").hidden = false;
  } else {
    $("sys-warning").hidden = true;
  }
}

function renderStatus() {
  const { status, report } = view;
  const { total, passed, waiting, redo, running } = status;
  const rest = Math.max(0, total - passed - status.review - status.failed);

  renderTopAndCounters();
  // Always keep live discovery synced (fixes old poll() bug!)
  renderAgentLive();

  $("review-empty").hidden = total > 0;
  $("review-body").hidden = total === 0;
  if ($("review-empty-extract")) {
    $("review-empty-extract").hidden = !(view.title && view.scan && total === 0);
  }
  $("need-model").hidden = Boolean(activeTranslatorModel());

  $("translate").hidden = running;
  $("translate").textContent = waiting ? t(`ترجمة ${number(waiting)}`, `Translate ${number(waiting)}`) : t("مكتمل", "Done");
  $("redo").hidden = running || !redo;
  $("redo").textContent = effectiveFixerModel()
    ? t(`تصحيح ${number(redo)}`, `Fix ${number(redo)}`)
    : t(`إعادة ترجمة ${number(redo)}`, `Redo ${number(redo)}`);
  $("check").hidden = running || !passed;
  $("export-lines").hidden = !view.file_mode;

  // Filter buttons
  const filters = [
    ["all", t("الكل", "All"), total],
    ["untranslated", t("غير مترجم", "Todo"), rest + status.failed],
    ["review", t("للمراجعة", "Review"), status.review],
    ["done", t("مترجم", "Done"), passed],
  ];
  if (!$("filters").childElementCount) {
    $("filters").append(...filters.map(([id]) => h("button", { type: "button", onclick: () => setFilter(id) }, h("span"), h("b"))));
  }
  all("button", $("filters")).forEach((node, i) => {
    node.firstChild.textContent = filters[i][1];
    node.lastChild.textContent = number(filters[i][2]);
    node.ariaPressed = String(review.filter === filters[i][0]);
  });

  // Speaker filter
  if (review.speaker && !(review.speaker in view.characters)) review.speaker = "";
  const speakers = Object.entries(view.characters || {})
    .filter(([name, lines]) => lines || name === review.speaker)
    .sort((a, b) => b[1] - a[1]);
  if (document.activeElement !== $("by-character")) {
    $("by-character").replaceChildren(
      option("", t("كل الشخصيات", "All speakers")),
      ...speakers.map(([name, lines]) => option(name, `${name} (${number(lines)})`)),
    );
    $("by-character").value = review.speaker;
  }

  // Compact Live Run Bar (NO cartoon bees!)
  renderLiveRunBar();

  // Persistent Cloud Batch Banner
  renderCloudBatchBar();

  // Compact Report Bar
  $("report").hidden = !report || running || reportClosed;
  if (report) {
    const issues = Object.entries(report.issues || {}).map(([k, v]) => `${k} (${number(v)})`);
    $("report-text").textContent = (report.left
      ? t(`توقفت الترجمة وبقي ${count(report.left, "line")}. `, `Stopped with ${count(report.left, "line")} left. `)
      : t("اكتملت الترجمة: ", "Finished: "))
      + t(
        `من أول مرة ${number(report.first_try)} · إصلاح تلقائي ${number(report.repaired)} · للمراجعة ${number(report.review)} · فشل ${number(report.failed)}`,
        `First try ${number(report.first_try)} · Repaired ${number(report.repaired)} · Review ${number(report.review)} · Failed ${number(report.failed)}`,
      )
      + (issues.length ? ` — ${listed(issues)}` : "");
    $("answer").hidden = !status.review;
    $("answer").textContent = t(`مراجعة ${number(status.review)}`, `Review ${number(status.review)}`);
  }

  // Selection summary & Tuning inputs
  const excluded = total - (status.selected ?? total);
  $("selection-note").replaceChildren(
    t("محدد: ", "Selected: "),
    fracNode(total - excluded, total),
    excluded ? t(` (مستبعد ${number(excluded)})`, ` (${number(excluded)} skipped)`) : "",
  );
  $("select-all").textContent = t(`تحديد (${number(review.total)})`, `Select (${number(review.total)})`);
  renderTuningPopover();
  renderLogs();
  sync();
}

function renderLiveRunBar() {
  const { status } = view;
  const { running, paused, stopping, queued, run_total } = status;
  const bar = $("live-run-bar");
  bar.hidden = !running;
  if (!running) return;

  const totalRun = Math.max(run_total || 0, queued || 0);
  const doneRun = Math.max(0, totalRun - (queued || 0));
  $("run-text").replaceChildren(
    paused ? t("متوقف مؤقتاً ", "Paused ") : t("جارٍ الترجمة ", "Translating "),
    fracNode(doneRun, totalRun),
  );
  $("run-progress").value = totalRun ? doneRun / totalRun : 0;
  $("pause").disabled = stopping;
  $("stop").disabled = stopping;
  $("pause").textContent = paused ? t("استئناف", "Resume") : t("إيقاف مؤقت", "Pause");
  $("stop").textContent = stopping ? t("جارٍ الإيقاف…", "Stopping…") : t("إيقاف", "Stop");

  // Compact worker status pills (replaces cartoon bees)
  const workers = status.workers || [];
  $("worker-pills").replaceChildren(...workers.slice(0, 8).map((w) => {
    const fixer = w.role === "fixer";
    const cls = `w-pill ${fixer ? "fixer" : ""} ${w.state}`;
    const label = fixer ? t("مصحح", "Fix") : `W${w.id}`;
    const mark = w.state === "working" ? "⟳" : w.state === "failed" ? "✕" : "✓";
    return h("span", { className: cls, title: `${label} · ${w.dialect || ""}` },
      h("bdi", { dir: "ltr", textContent: `${label} ${mark}${number(w.done)}` }));
  }));

  // Also update drawer if open
  if ($("modal-run-log").open) renderRunDrawer();
}

function renderRunDrawer() {
  const workers = view.status.workers || [];
  $("drawer-workers").replaceChildren(...(workers.length ? workers.map((w) => h("li", {},
    h("strong", { textContent: w.role === "fixer" ? t("المصحح (Fixer)", "Fixer") : t(`وكيل ${number(w.id)}`, `Worker ${number(w.id)}`) }),
    h("span", { className: "quiet", textContent: `${w.state} · ${t("أنجز", "Done")}: ${number(w.done)}${w.failed ? ` · ${t("فشل", "Failed")}: ${number(w.failed)}` : ""}` }),
    w.dialect && h("small", { textContent: w.dialect }),
  )) : [h("li", { className: "quiet", textContent: t("لا توجد بيانات وكلاء بعد.", "No worker activity yet.") })]));
  $("drawer-log").textContent = (view.status.log || []).join("\n");
}

function renderCloudBatchBar() {
  const cb = view.cloud_batch || view.status?.cloud_batch || null;
  const bar = $("cloud-batch-bar");
  bar.hidden = !cb;
  if (!cb) return;

  $("cb-state-pill").textContent = cb.state || "pending";
  $("cb-state-pill").className = `pill ${cb.is_succeeded ? "ok" : cb.is_failed ? "bad" : "accent"}`;
  $("cb-summary").replaceChildren(
    t("دفعة سحابية (", "Cloud Batch ("),
    ltr(cb.provider_id),
    "): ",
    fracNode(cb.completed, cb.total),
    t(` طلب · ${count(cb.total_lines, "line")}`, ` reqs · ${count(cb.total_lines, "line")}`),
  );
  $("cb-id").textContent = cb.batch_id || "";
  $("cb-collect").hidden = !cb.is_succeeded;
  $("cb-cancel").hidden = cb.is_done;
}

function renderTuningPopover() {
  const { prefs } = view;
  const prov = activeTranslatorProvider();
  fill($("tune-workers"), String(prefs.workers || 4));
  fill($("tune-batch-lines"), String(prefs.batch_lines || 60));
  fill($("tune-batch-words"), String(prefs.batch_words || 0));
  fill($("tune-rpm"), String(prov?.rate_limit_rpm ?? 0));
  fill($("tune-timeout"), String(prov?.timeout_secs ?? 120));

  const oneLine = translationOnly(activeTranslatorModel());
  $("tune-batch-lines").disabled = $("tune-batch-words").disabled = oneLine;
  $("tuning-note").textContent = oneLine
    ? t("نموذج Riva يترجم سطراً واحداً لكل طلب.", "Riva models translate 1 line per request.")
    : t("التعديلات تسري فوراً حتى أثناء التشغيل الجاري.", "Changes apply immediately, even mid-run.");
}

function renderLogs() {
  const text = (view.status.log || []).join("\n");
  $("know-log").hidden = !text;
  $("know-log").querySelector("pre").textContent = text;
  if ($("modal-run-log").open) $("drawer-log").textContent = text;
}

function sync() {
  const { status } = view;
  const idle = !busy && !status.running;
  all("[data-idle], .game-card").forEach((n) => (n.disabled = !idle));
  $("btn-import").disabled = !idle || !status.total;
  $("translate").disabled = !idle || !status.waiting || !activeTranslatorModel();
  $("redo").disabled = !idle || !activeTranslatorModel();
  $("page-back").disabled = review.page === 0;
  $("page-next").disabled = review.page + 1 >= review.pages;
  $("export-lines").disabled = !idle || !status.passed;

  const voiceRun = $("voice-run");
  if (voiceRun) voiceRun.disabled = !idle || voiceRun.dataset.empty === "1";

  all("#page-cast .tab :is(input:not([type=search]), select:not(#cast-filter), textarea)").forEach((f) => (f.disabled = busy));
  $("online").disabled = busy || !view.settings.title;
  $("wiki-search").disabled = !idle || !$("wiki-address").value.trim();
  $("group-add").disabled = busy || !$("group-name").value.trim();
  $("place-add").disabled = busy || !$("place-name").value.trim();
  $("add-character").querySelector("button").disabled = busy || !$("new-character").value.trim();

  // Publish sync
  const form = $("pack-form");
  const fromFiles = form.elements.source?.value === "files";
  const blocked = fromFiles
    ? view.pack_files.length ? "" : t("اختر الملفات المترجمة أولاً.", "Choose translated files first.")
    : status.passed ? "" : t("ترجم سطراً واحداً على الأقل أولاً.", "Translate at least one line first.");
  $("pack-blocked").hidden = !(status.running || blocked);
  $("pack-blocked").textContent = status.running ? t("انتظر انتهاء الترجمة أو أوقفها.", "Wait for translation to finish, or stop it.") : blocked;
  $("pack-fix").hidden = fromFiles || Boolean(status.passed);
  $("pack-fix").dataset.page = status.total ? "translate" : "projects";
  all("input, select", form).forEach((f) => {
    if (f.name && f.name !== "source") f.disabled = !idle;
  });
  const hasToken = Boolean(view.catalog_token_saved || $("catalog-token").value.trim());
  $("save-pack").disabled = !idle || Boolean(blocked);
  $("upload-pack").disabled = !idle || Boolean(blocked);
  updateCatalogStatus(hasToken);

  // Direct install & restore buttons sync
  const hasGameDir = Boolean(installStatus?.has_game_folder && view.title && !view.file_mode);
  const canInstallDirect = idle && hasGameDir && !blocked && !installStatus?.error;
  const canRestoreDirect = idle && hasGameDir && Boolean(installStatus?.installed || (installStatus?.backup_files > 0 && !installStatus?.error));
  if ($("install-direct-pack")) $("install-direct-pack").disabled = !canInstallDirect;
  if ($("restore-direct-pack")) $("restore-direct-pack").disabled = !canRestoreDirect;
  if ($("reset-install-record")) $("reset-install-record").disabled = !idle || !hasGameDir;
  if ($("proj-btn-install")) $("proj-btn-install").disabled = !idle || !hasGameDir || !status.passed || Boolean(installStatus?.error);
  if ($("proj-btn-restore")) $("proj-btn-restore").disabled = !canRestoreDirect;

  // Single file sync
  $("analyze-file").disabled = !idle || !$("file-text").value.trim();
  $("export-file").disabled = !idle || !view.source_file;

  // Agent Pack sync
  const canAgentPack = Boolean(view.status.total > 0 || view.scan);
  if ($("ap-page-export-btn")) $("ap-page-export-btn").disabled = !idle || !canAgentPack;
  if ($("ap-page-import-last")) $("ap-page-import-last").disabled = !idle || !canAgentPack;
  if ($("ap-page-import-folder")) $("ap-page-import-folder").disabled = !idle || !canAgentPack;
  if ($("ap-page-import-file")) $("ap-page-import-file").disabled = !idle || !canAgentPack;
  if ($("ap-existing-import")) $("ap-existing-import").disabled = !idle || !canAgentPack;

  // Provider key add sync
  $("pv-key-add-btn").disabled = !$("pv-key-secret").value.trim();

  review.rows.forEach((row) => row.node && lockRow(row));
}

/* ---------- 1. PROJECTS PAGE ---------- */

function keptEnglish() {
  const names = (view.types || []).filter((tp) => !tp.selected).map((tp) => t(...TYPES[tp.id]));
  return names.length ? t(`تبقى بالإنجليزية: ${listed(names)}.`, `Stays in English: ${listed(names)}.`) : "";
}

function renderProjects() {
  const { scan, status, settings, title } = view;
  const hasProject = Boolean(title);
  $("project-card").hidden = !hasProject;
  $("games-picker-card").hidden = hasProject && !showGamePicker;
  $("single-file-card").hidden = !(showSingleFile || view.file_mode);

  $("picker-title").textContent = hasProject ? t("تبديل اللعبة", "Switch game") : t("اختر لعبة للترجمة", "Choose a game to translate");
  $("open-last").hidden = $("last-path-wrap").hidden = !view.game_dir || hasProject;
  $("last-path").textContent = view.game_dir || "";

  // Render installed games
  const query = $("game-search").value.trim().toLowerCase();
  const shown = (games ?? []).filter((g) => g.title.toLowerCase().includes(query));
  $("game-search").hidden = !games?.length;
  $("games-note").textContent =
    games === null ? t("جارٍ البحث عن الألعاب المثبتة…", "Scanning installed games…")
    : !games.length ? t("لم يُعثر على ألعاب مثبتة. اختر مجلد اللعبة يدوياً.", "No installed games found. Pick a folder manually.")
    : !shown.length ? t("لا توجد لعبة مطابقة.", "No matching games.") : "";

  rebuild($("games"), ...shown.map((game) => {
    const isOpen = hasProject && view.game_dir === game.path;
    const card = h("button", { type: "button", className: "game-card", onclick: () => openGame(game.path) },
      h("div", { className: "game-card-top" },
        h("b", {}, h("bdi", { dir: "auto", textContent: game.title })),
        h("span", { className: `pill ${isOpen ? "accent" : ""}`, textContent: isOpen ? `${game.store} · ${t("مفتوحة", "Open")}` : game.store }),
      ),
      ltr(game.path, "path"),
    );
    if (isOpen) card.setAttribute("aria-current", "true");
    return h("li", {}, card);
  }));

  // Single-file path
  $("file-path-wrap").hidden = !view.source_file;
  $("file-path").textContent = view.source_file ?? "";

  if (!hasProject) {
    $("mode-chooser-card").hidden = true;
    return;
  }

  $("proj-title").firstChild.textContent = title;
  $("proj-engine").textContent = scan ? [scan.engine, scan.detail].filter(Boolean).join(" · ") : t("بدون فحص", "Unscanned");
  $("proj-root").textContent = scan?.root ?? view.game_dir;
  $("no-scan").hidden = Boolean(scan) || busy;

  const extracted = status.total > 0;
  $("proj-text-section").hidden = !scan && !extracted;
  $("proj-stats").hidden = $("proj-meter").hidden = !extracted;
  if (extracted) {
    $("st-total").textContent = number(status.total);
    $("st-passed").textContent = number(status.passed);
    $("st-review").textContent = number(status.review);
    $("st-failed").textContent = number(status.failed);
    $("st-waiting").textContent = number(status.waiting);
  }
  $("proj-text-note").textContent = extracted
    ? t("يمكنك إعادة الاستخراج عند تحديث اللعبة (يتم حفظ ترجماتك السابقة).", "You can re-extract after game updates without losing existing translations.")
    : t("لم تُستخرج النصوص بعد — يمكنك الاستخراج هنا أو اختيار طريقة الترجمة أدناه مباشرة.", "Text not extracted yet — extract here or choose a translation mode below right away.");

  $("btn-extract").textContent = extracted ? t("إعادة الاستخراج", "Re-extract") : t("استخراج النصوص", "Extract text");
  $("btn-extract").classList.toggle("primary", !extracted);
  $("src-lang-wrap").hidden = $("btn-extract").hidden = $("btn-auto-setup").hidden = $("lang-files").hidden = $("target-note").hidden = !scan;
  $("btn-import").hidden = !extracted;

  const skipped = view.skipped ?? [];
  $("skipped").hidden = !skipped.length;
  $("skipped-title").textContent = t(`ملفات تعذرت قراءتها (${number(skipped.length)})`, `Unread files (${number(skipped.length)})`);
  $("skipped-list").replaceChildren(...skipped.map((line) => h("li", { textContent: line })));

  renderModeChooser();

  if (!scan) return;
  const select = $("source-language");
  const chosen = select.dataset.root === scan.root && scan.languages.some((l) => l.code === select.value) ? select.value : settings.source_lang;
  select.dataset.root = scan.root;
  select.replaceChildren(...scan.languages.map((l) => option(l.code, l.code)));
  select.value = chosen;
  renderLangFiles();

  const shipped = scan.languages.some((l) => l.code === settings.target_lang);
  $("target-note").replaceChildren(
    shipped ? t("ستظهر العربية مكان اللغة ", "Arabic replaces language ") : t("ستُضاف العربية كلغة جديدة ", "Arabic will be added as "),
    ltr(settings.target_lang),
    ". ",
    keptEnglish(),
  );
  renderInstallStatus();
}

function renderModeChooser() {
  const card = $("mode-chooser-card");
  if (!card) return;
  const canChoose = Boolean(view?.title && (view.scan || view.status.total > 0));
  card.hidden = !canChoose;
  if (!canChoose) return;

  $("mode-card-external").classList.toggle("is-selected", translationMode === "external");
  $("mode-card-studio").classList.toggle("is-selected", translationMode === "studio");

  const extPill = $("mode-ext-status-pill");
  const arShardLabel = (n) => n === 1 ? "ملف واحد" : n === 2 ? "ملفان" : `${number(n)} ملفات`;
  if (agentPackStatus?.exists) {
    extPill.hidden = false;
    extPill.className = "pill ok";
    extPill.textContent = t(
      `حزمة جاهزة · ${arShardLabel(agentPackStatus.shard_count)}`,
      `Pack ready · ${number(agentPackStatus.shard_count)} shard(s)`,
    );
  } else if (translationMode === "external") {
    extPill.hidden = false;
    extPill.className = "pill accent";
    extPill.textContent = t("المسار النشط", "Active");
  } else {
    extPill.hidden = true;
  }

  const trModel = activeTranslatorModel();
  const studioPill = $("mode-studio-model-pill");
  studioPill.className = `pill ${trModel ? "ok" : "warn"}`;
  studioPill.textContent = trModel || t("يحتاج اختيار نموذج", "Needs model setup");

  $("choose-mode-external").classList.toggle("primary", translationMode !== "studio");
  $("choose-mode-studio").classList.toggle("primary", translationMode === "studio");
  $("choose-mode-external").textContent = translationMode === "external"
    ? t("متابعة حزمة الوكيل الخارجي", "Continue External Agent Pack")
    : t("استخدام حزمة الوكيل الخارجي", "Use External Agent Pack");
  $("choose-mode-studio").textContent = translationMode === "studio"
    ? t("متابعة الوكيل داخل الاستوديو", "Continue In-Studio Agent")
    : t("الدخول إلى الوكيل داخل الاستوديو", "Use In-Studio Agent");
}

function openExternalAgentMode() {
  translationMode = "external";
  go("agent-pack");
}

async function openStudioAgentMode({ autoExtract = false } = {}) {
  translationMode = "studio";
  if (autoExtract && view?.status?.total === 0 && view?.scan) {
    await extract();
    if (!view?.status?.total) {
      render();
      return;
    }
  }
  go("translate");
}

function renderLangFiles() {
  const language = view.scan?.languages.find((l) => l.code === $("source-language").value);
  const files = $("lang-files").open && language ? language.files : [];
  $("file-paths").replaceChildren(...files.map((f) => h("li", { textContent: f })));
}

/* ---------- 2. CAST & VOICE CASTING ---------- */

const GENDERS = { unknown: ["غير معروف", "Unknown"], male: ["ذكر", "Male"], female: ["أنثى", "Female"], non_binary: ["غير ذلك", "Non-binary"] };
const SOURCES = { user: ["أضفته أنت", "Added by you"], fandom: ["من الويكي", "From wiki"], model: ["تخمين النموذج", "Model guess"], text: ["من نص اللعبة", "Game text"] };
const sourceName = (src) => (SOURCES[src] ? t(...SOURCES[src]) : src);
const knownCharacter = (name) => (view.knowledge?.characters ?? []).find((c) => same(c.name, name));
const confirmCharacter = (name, edit) => change("confirm_character", { character: { ...(knownCharacter(name) ?? { name, source: "user" }), ...edit } });
const saveNotes = () => change("save_notes", { notes: $("notes").value, glossary: $("glossary").value, wikiAddress: $("wiki-address").value });
const dialogueOf = (name) => Math.max(knownCharacter(name)?.dialogue_lines ?? 0, view.characters[name] ?? 0);
const isSearching = () => searching || Boolean(view?.status?.discovering);

function originBadge(character, field) {
  const from = character.origin?.[field];
  const names = { wiki: ["من الويكي", "wiki"], text: ["من النص", "text"], model: ["تخمين", "guess"], user: ["تعديلك", "yours"] };
  const value = character[field];
  const empty = !value?.length || value === "unknown";
  return !empty && names[from] && h("span", { className: `badge ${from === "model" ? "guess" : ""}`, textContent: t(...names[from]) });
}

function renderCast() {
  const { knowledge, settings, status, accent_assignments } = view;
  const { characters, places, wiki } = knowledge;
  const has = status.total > 0;

  $("cast-empty").hidden = has;
  $("cast-body").hidden = !has;

  fillAccents($("cast-default-accent"), accent_assignments?.default_accent_id ?? "");
  $("cast-priority").value = priorityList(accent_assignments).join(",");

  const searched = Boolean(wiki || places.length || characters.some((c) => c.source !== "text"));
  const asking = askWiki ?? view.wiki_missing;
  $("discover").hidden = !has || asking;
  $("discover").textContent = searched ? t("إعادة التعرّف على الشخصيات", "Re-discover cast") : t("تعرّف على الشخصيات", "Discover cast");
  $("discover").classList.toggle("primary", !searched);

  $("know-warning").hidden = !view.warning;
  $("know-warning").textContent = view.warning ? `${view.warning}` : "";

  renderAgentLive();

  $("wiki-ask").hidden = !asking;
  fill($("wiki-address"), knowledge.wiki_address);
  $("wiki-ask-note").textContent = view.wiki_missing
    ? t("لم يُعثر على ويكي تلقائياً. الصق رابط ويكي اللعبة هنا أو أكمل بدونه.", "No wiki was found automatically. Paste the game's wiki URL or continue without it.")
    : t("الصق رابط أي صفحة من الويكي الصحيح.", "Paste any page URL from the right wiki.");

  $("tab-cast-count").textContent = number(Object.keys(view.characters || {}).length);
  all("#cast-tabs [role=tab]").forEach((node) => (node.ariaSelected = String(node.dataset.tab === castTab)));
  all("#cast-body .tab").forEach((node) => (node.hidden = node.id !== `tab-${castTab}`));

  renderPeople();
  renderAssignments();

  // Lore tab
  $("online").checked = Boolean(view.prefs.online_wiki && settings.title);
  $("online-note").replaceChildren(...(settings.title
    ? [t("يُرسل اسم اللعبة فقط: ", "Only the game title is sent: "), h("bdi", { dir: "auto", textContent: settings.title })]
    : [t("غير متاح لملف منفصل.", "Not available in single-file mode.")]));
  $("wiki").hidden = !wiki;
  if (wiki) {
    $("open-wiki").textContent = wiki.title;
    $("open-wiki").title = wiki.url;
    $("wiki-provider").replaceChildren(ltr(wiki.provider));
    $("other-wiki").hidden = asking;
    $("wiki-summary").textContent = wiki.summary;
  }
  $("places").hidden = !places.length;
  $("places-title").textContent = t(`الأماكن المكتشفة (${number(places.length)})`, `Discovered places (${number(places.length)})`);
  $("place-list").replaceChildren(...places.map((p) => h("li", {},
    h("b", {}, h("bdi", { dir: "auto", textContent: p.name })),
    " ",
    h("small", { textContent: sourceName(p.source) }),
    p.summary && h("div", { className: "quiet xs-text", dir: "auto", textContent: p.summary }),
  )));
  fill($("notes"), knowledge.notes);
  fill($("glossary"), knowledge.glossary);
}

const AGENT_STATES = { waiting: ["ينتظر", "Waiting"], running: ["يعمل", "Working"], done: ["انتهى", "Done"], failed: ["فشل", "Failed"], stopped: ["أُوقف", "Stopped"] };

function stageText() {
  if (view.status.discovery_stopping) return t("جارٍ إيقاف الوكلاء…", "Stopping agents…");
  const steps = view.status.agent_steps ?? [];
  const step = steps.findLast((s) => s.status === "running") ?? steps.at(-1);
  if (step) return isEnglish() ? step.title_en : step.title_ar;
  return t("الوكلاء يحللون ملفات اللعبة…", "Agents are analyzing game files…");
}

function renderAgentLive() {
  const active = isSearching();
  const agents = view.status.agents ?? [];
  $("page-cast").classList.toggle("searching", active);
  $("agent-live").hidden = !active;

  const failed = agents.filter((a) => a.state === "failed").length;
  const outcome = view.status.discovery_outcome;
  const msg = outcome === "stopped"
    ? t("أُوقف البحث قبل اكتماله؛ البيانات السابقة محفوظة كما هي.", "Discovery stopped early; previously saved cast was preserved.")
    : outcome === "failed"
      ? t("تعذر إكمال البحث. راجع سجل العمل للتفاصيل.", "Discovery failed. Check the work log for details.")
      : failed ? t(`اكتمل البحث مع تعثر ${number(failed)} من الوكلاء.`, `Discovery finished with ${number(failed)} failed agent(s).`) : "";
  $("search-outcome").hidden = active || !msg;
  $("search-outcome").textContent = msg;
  if (!active) return;

  const secs = view.status.discovery_seconds ?? 0;
  $("agent-time").textContent = `\u2066${Math.floor(secs / 60)}:${String(secs % 60).padStart(2, "0")}\u2069`;
  setText($("agent-stage"), stageText());

  const en = isEnglish();
  // Show only active/relevant cards: always Director/Planner + any non-waiting helper.
  const visibleAgents = agents.filter((a) => a.id === "director" || a.id === "planner" || a.state !== "waiting");
  const waitingHelpers = agents.filter((a) => a.id !== "director" && a.id !== "planner" && a.state === "waiting");
  const doneCount = visibleAgents.filter((a) => a.state === "done").length;

  $("agent-count").hidden = !visibleAgents.length;
  $("agent-count").replaceChildren(...(visibleAgents.length
    ? [fracNode(doneCount, visibleAgents.length), h("span", { textContent: t("وكلاء", "agents") })]
    : []));

  $("agent-waiting-pill").hidden = !waitingHelpers.length;
  $("agent-waiting-pill").textContent = waitingHelpers.length
    ? t(`+${number(waitingHelpers.length)} بانتظار المهام`, `+${number(waitingHelpers.length)} queued`)
    : "";

  $("stop-discovery").disabled = Boolean(view.status.discovery_stopping);

  // Prominent Live Dynamic Steps Timeline (view.status.agent_steps)
  const steps = view.status.agent_steps ?? [];
  $("agent-steps").replaceChildren(...(steps.length ? steps.map((s) => {
    const st = s.status || "running";
    const title = en ? (s.title_en || s.title_ar) : (s.title_ar || s.title_en);
    const detail = en ? (s.detail_en || s.detail || s.detail_ar) : (s.detail_ar || s.detail || s.detail_en);
    const icon = st === "running"
      ? h("span", { className: "step-icon" }, h("span", { className: "pulse-dot" }))
      : h("span", { className: "step-icon", textContent: st === "done" ? "✓" : "✕" });
    return h("li", { className: `step-item ${st}` },
      icon,
      h("div", { className: "step-body" },
        h("div", { className: "step-title", textContent: title }),
        detail && h("div", { className: "step-detail", textContent: detail }),
      ),
    );
  }) : [h("li", { className: "step-item running" },
    h("span", { className: "step-icon" }, h("span", { className: "pulse-dot" })),
    h("div", { className: "step-body" },
      h("div", { className: "step-title", textContent: t("جارٍ تهيئة الوكيل المخطّط…", "Initializing Planner agent…") }),
      h("div", { className: "step-detail", textContent: t("يقرأ بنية اللعبة ويختار الأدوات المناسبة.", "Inspecting game structure and selecting tools.") }),
    ),
  )]));

  // Live Agent Thoughts Feed (only shown when non-empty)
  const thoughts = (view.status.agent_thoughts ?? []).slice(-6);
  $("agent-thoughts-box").hidden = !thoughts.length;
  $("agent-thoughts").replaceChildren(...thoughts.map((line) => h("li", { dir: "auto", textContent: line })));

  // Active Worker Cards (Director + active/finished helpers only)
  $("agent-cards-box").hidden = !visibleAgents.length;
  $("agent-cards").replaceChildren(...visibleAgents.map((a) => {
    const prog = h("progress", { max: a.total || 1 });
    if (a.total) prog.value = Math.min(a.done, a.total);
    else if (a.state !== "running") prog.value = a.state === "done" ? 1 : 0;
    return h("li", { className: a.state },
      h("div", { className: "agent-card-top" },
        h("b", { textContent: en ? a.name_en : a.name_ar }),
        h("span", { className: "quiet", textContent: t(...(AGENT_STATES[a.state] ?? AGENT_STATES.running)) }),
      ),
      h("small", { textContent: en ? a.activity_en : a.activity_ar }),
      prog,
      a.total > 0 && fracNode(a.done, a.total, "quiet"),
    );
  }));
}

function castNames() {
  const filter = $("cast-filter").value;
  const query = $("cast-search").value.trim().toLowerCase();
  const names = Object.keys(view.characters || {}).sort((a, b) =>
    dialogueOf(b) - dialogueOf(a) || (knownCharacter(b)?.mentions ?? 0) - (knownCharacter(a)?.mentions ?? 0) || a.localeCompare(b));
  const anyoneSpeaks = names.some((n) => dialogueOf(n) > 0);
  return names.filter((name) => {
    const c = knownCharacter(name);
    if (filter === "speaking" && anyoneSpeaks && !dialogueOf(name)) return false;
    if (filter === "custom" && !c?.accent) return false;
    if (filter === "ask" && !(view.unclear || []).includes(name)) return false;
    return !query || [name, c?.arabic_name, c?.role, c?.bio, c?.place, ...(c?.groups ?? [])].filter(Boolean).join(" ").toLowerCase().includes(query);
  });
}

function characterInitials(name) {
  const parts = String(name || "").trim().split(/\s+/).filter(Boolean);
  if (!parts.length) return "?";
  if (parts.length === 1) return [...parts[0]].slice(0, 2).join("").toUpperCase();
  return ([...parts[0]][0] + [...parts[1]][0]).toUpperCase();
}

function safeAvatarUrl(url) {
  const trimmed = String(url || "").trim();
  return /^https:\/\//i.test(trimmed) ? trimmed : "";
}

// In-memory avatar cache keyed by "<gameTitle>\0<characterName>" so portraits
// load once per character and never spam network/IPC requests on re-renders.
const avatarCache = new Map();
const avatarQueue = [];
let avatarInFlight = 0;
const MAX_AVATAR_CONCURRENCY = 4;

function avatarCacheKey(name) {
  const game = String(view?.settings?.title || "").trim().toLowerCase();
  return `${game}\0${String(name || "").trim().toLowerCase()}`;
}

function drainAvatarQueue() {
  while (avatarInFlight < MAX_AVATAR_CONCURRENCY && avatarQueue.length > 0) {
    const task = avatarQueue.shift();
    avatarInFlight += 1;
    task()
      .catch(() => {})
      .finally(() => {
        avatarInFlight -= 1;
        drainAvatarQueue();
      });
  }
}

function enqueueAvatarResolve(key, name, initialUrl, priority) {
  const existing = avatarCache.get(key);
  if (existing) {
    if (existing.status === "ready" || existing.status === "empty") {
      return Promise.resolve(existing);
    }
    if (existing.promise) return existing.promise;
  }

  let settle;
  const promise = new Promise((resolve) => {
    settle = resolve;
  });
  const entry = { status: "loading", avatar_url: initialUrl || null, data_url: null, promise };
  avatarCache.set(key, entry);

  const runTask = async () => {
    try {
      const res = await invoke("resolve_character_avatar", {
        gameTitle: String(view?.settings?.title || ""),
        characterName: name,
        avatarUrl: initialUrl || null,
      });
      const resolvedUrl = safeAvatarUrl(res?.avatar_url);
      const dataUrl = typeof res?.data_url === "string" && res.data_url.startsWith("data:image/") ? res.data_url : null;
      const done = {
        status: (dataUrl || resolvedUrl) ? "ready" : "empty",
        avatar_url: resolvedUrl || null,
        data_url: dataUrl,
      };
      avatarCache.set(key, done);
      if (resolvedUrl) {
        const ch = knownCharacter(name);
        if (ch && !ch.avatar_url) ch.avatar_url = resolvedUrl;
      }
      settle(done);
    } catch {
      const done = { status: "empty", avatar_url: initialUrl || null, data_url: null };
      avatarCache.set(key, done);
      settle(done);
    }
  };

  if (priority) avatarQueue.unshift(runTask);
  else avatarQueue.push(runTask);
  drainAvatarQueue();
  return promise;
}

function mountAvatarSrc(wrap, name, src, fallback, isExternal) {
  if (!wrap.isConnected || !src) return;
  const attrs = {
    className: "char-avatar-img",
    src,
    alt: name,
  };
  if (isExternal) {
    attrs.referrerPolicy = "no-referrer";
    attrs.loading = "lazy";
  }
  const img = h("img", attrs);
  img.addEventListener("error", () => {
    img.remove();
    if (!fallback.isConnected) wrap.append(fallback);
  });
  wrap.replaceChildren(img);
}

const avatarObserver = typeof IntersectionObserver !== "undefined"
  ? new IntersectionObserver((entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue;
        const el = entry.target;
        avatarObserver.unobserve(el);
        const fn = el._resolveAvatar;
        if (typeof fn === "function") {
          el._resolveAvatar = null;
          fn();
        }
      }
    }, { rootMargin: "120px" })
  : null;

function characterAvatar(name, character, size, toneId) {
  const fallback = h("span", { className: "char-avatar-fallback", textContent: characterInitials(name) });
  const wrap = toned(h("span", { className: `char-avatar ${size}`, "aria-hidden": "true" }), toneId);
  const key = avatarCacheKey(name);
  const cached = avatarCache.get(key);
  const url = safeAvatarUrl(character?.avatar_url) || safeAvatarUrl(cached?.avatar_url);

  if (cached?.data_url) {
    const img = h("img", {
      className: "char-avatar-img",
      src: cached.data_url,
      alt: name,
    });
    img.addEventListener("error", () => {
      img.remove();
      wrap.append(fallback);
    });
    wrap.append(img);
    return wrap;
  }

  const triggerResolve = (initialUrl, priority, allowDirectFallback) => {
    enqueueAvatarResolve(key, name, initialUrl, priority).then((res) => {
      if (res?.data_url) {
        mountAvatarSrc(wrap, name, res.data_url, fallback, false);
      } else if (allowDirectFallback && res?.avatar_url && res.avatar_url !== initialUrl) {
        // Real WebView2 can load Fandom CDN images directly via <img referrerPolicy="no-referrer">
        // even when server-side HTTP clients receive Cloudflare 403.
        mountAvatarSrc(wrap, name, res.avatar_url, fallback, true);
      }
    });
  };

  if (url) {
    const img = h("img", {
      className: "char-avatar-img",
      src: url,
      alt: name,
      referrerPolicy: "no-referrer",
      loading: "lazy",
    });
    img.addEventListener("error", () => {
      img.remove();
      if (!fallback.isConnected) wrap.append(fallback);
      triggerResolve(url, size === "lg", false);
    });
    wrap.append(img);
  } else {
    wrap.append(fallback);
    if (!cached && view?.prefs?.online_wiki !== false) {
      if (size === "lg" || !avatarObserver) {
        triggerResolve(null, size === "lg", true);
      } else {
        wrap._resolveAvatar = () => triggerResolve(null, false, true);
        avatarObserver.observe(wrap);
      }
    }
  }
  return wrap;
}

function renderPeople() {
  const names = castNames();
  if (!names.includes(pickedChar)) pickedChar = names[0] ?? "";

  const unclear = (view.unclear || []).length;
  $("unclear-banner").hidden = !(unclear > 0 && $("cast-filter").value !== "ask");
  $("unclear-banner").textContent = t(
    `${count(unclear, "character")} بدون جنس محدد — اضغط للمراجعة`,
    `${count(unclear, "character")} with unknown gender — click to filter`,
  );

  const rows = names.map((name) => {
    const c = knownCharacter(name);
    const lines = dialogueOf(name);
    const effId = effectiveAccent(c, view.accent_assignments).id;
    const item = h("button", { type: "button", className: "roster-item", onclick: () => pickCharacter(name) },
      characterAvatar(name, c, "sm", effId),
      h("div", { className: "roster-info" },
        h("b", {}, h("bdi", { dir: "auto", textContent: name })),
        h("small", {
          textContent: listed([
            c?.arabic_name,
            lines ? count(lines, "line") : t("بدون حوار", "no dialogue"),
            (view.unclear || []).includes(name) && t("الجنس؟", "gender?"),
          ]),
        }),
      ),
      tag(effId),
    );
    item.dataset.name = name;
    if (name === pickedChar) item.setAttribute("aria-current", "true");
    return h("li", {}, item);
  });

  const emptyMsg = !Object.keys(view.characters || {}).length
    ? t("لا توجد شخصيات بعد. اضغط «تعرّف على الشخصيات» أو أضف واحدة بالأسفل.", "No characters yet. Click Discover cast or add one below.")
    : t("لا توجد شخصيات مطابقة.", "No matching characters.");

  rebuild($("people"), ...(rows.length ? rows : [h("li", { className: "quiet sm-text", style: "padding:14px", textContent: emptyMsg })]));
  renderPerson();
}

function pickCharacter(name) {
  pickedChar = name;
  all("#people button[data-name]").forEach((n) => {
    if (n.dataset.name === name) n.setAttribute("aria-current", "true");
    else n.removeAttribute("aria-current");
  });
  renderPerson();
}

function renderPerson() {
  const box = $("person");
  if (!pickedChar) {
    box.replaceChildren(h("p", { className: "quiet", textContent: t("اختر شخصية من القائمة لعرض تفاصيلها ولهجتها.", "Select a character to view their sheet and dialect.") }));
    return;
  }
  const name = pickedChar;
  const c = knownCharacter(name) ?? { name, gender: "unknown", aliases: [], groups: [], samples: [] };
  const assigned = view.accent_assignments;
  const voice = effectiveAccent(c, assigned);
  const accent = accentList().find((a) => a.id === voice.id);
  const groups = (c.groups ?? []).map((g) => g.trim()).filter(Boolean);
  const place = (c.place ?? "").trim().toLowerCase();

  const setVoice = (edit) => change("set_voice", { name, accent: c.accent ?? "", groups: groups.join(", "), place, ...edit });
  const field = (key, ar, en, node, wide) => h("label", { className: `field ${wide ? "wide" : ""}` },
    h("span", {}, t(ar, en), originBadge(c, key)),
    Object.assign(node, { value: c[key] ?? "", onchange: (e) => confirmCharacter(name, { [key]: e.target.value.trim() }) }),
  );

  const genderSel = h("select", {}, ...Object.entries(GENDERS).map(([v, names]) => option(v, t(...names))));
  const groupsMap = assigned?.group_accent_ids ?? {};
  const otherGroups = [...new Set([...(view.knowledge.characters || []).flatMap((x) => x.groups ?? []), ...Object.keys(groupsMap)].map((g) => g.trim().toLowerCase()))]
    .filter((g) => g && !groups.some((own) => own.toLowerCase() === g)).sort();
  const addGroupSel = h("select", { onchange: (e) => e.target.value && setVoice({ groups: [...groups, e.target.value].join(", ") }) },
    option("", t("+ إضافة إلى مجموعة…", "+ Add to group…")),
    ...otherGroups.map((g) => option(g, groupsMap[g] ? `${g} (${accentName(groupsMap[g])})` : g)));

  const placesList = [...new Set([...(view.knowledge.places || []).map((p) => p.name), ...(view.knowledge.characters || []).map((x) => x.place ?? ""), ...Object.keys(assigned?.place_accent_ids ?? {}), place]
    .map((p) => p.trim().toLowerCase()).filter(Boolean))].sort();
  const placeSel = h("select", { onchange: (e) => setVoice({ place: e.target.value }) },
    option("", t("بدون مكان", "No place")),
    ...placesList.map((p) => option(p, assigned?.place_accent_ids?.[p] ? `${p} (${accentName(assigned.place_accent_ids[p])})` : p)));
  placeSel.value = place;

  const dialectSel = fillAccents(
    h("select", { onchange: (e) => change("set_character_accent", { name, accentId: e.target.value || null }) }),
    c.accent ?? "",
    t("تلقائي (حسب المجموعة أو المكان أو اللعبة)", "Automatic (group / place / game)"),
  );

  const voiceRun = btn(t("ترجمة سطوره بهذه اللهجة", "Translate their lines"), () => retranslateSpeaker(name), { id: "voice-run", disabled: true });
  voiceRun.dataset.empty = "1";
  invoke("speaker_work", { name }).then(([again, fresh]) => {
    if (again) voiceRun.textContent = t("إعادة ترجمة سطوره بهذه اللهجة", "Retranslate their lines");
    voiceRun.dataset.empty = (again + fresh) ? "0" : "1";
    voiceRun.disabled = busy || view.status.running || !(again + fresh);
  }).catch(() => {});

  const voiceCard = toned(h("div", { className: "voice-card" },
    h("div", { className: "voice-card-row" },
      h("label", { className: "field" }, h("span", { textContent: t("اللهجة المخصّصة للشخصية", "Character dialect") }), dialectSel),
      voiceRun,
    ),
    h("small", { textContent: `${t("اللهجة الفعّالة الآن", "Active now")}: ${accentName(voice.id)} · ${voice.from}` }),
    accent?.examples?.[0] && h("q", { dir: "rtl", lang: "ar", textContent: accent.examples[0].target }),
  ), voice.id);

  const saidBox = h("div", { id: "said" });

  rebuild(box,
    h("div", { className: "person-head" },
      h("div", { className: "person-head-start" },
        characterAvatar(name, c, "lg", voice.id),
        h("h2", {}, h("bdi", { dir: "auto", textContent: name }), c.arabic_name && h("small", { textContent: c.arabic_name })),
      ),
      h("div", { className: "btn-group" },
        btn(t("عرض سطوره", "Show lines"), () => showLinesOf(name), { disabled: !view.characters[name] }),
        btn(t("ليس شخصية", "Dismiss"), () => dismissCharacter(name), { className: "btn danger sm" }),
      ),
    ),
    h("p", { className: "quiet sm-text", textContent: listed([c.source && sourceName(c.source), c.mentions && t(`ذُكر ${count(c.mentions, "time")}`, `mentioned ${count(c.mentions, "time")}`), c.aliases?.length && listed(c.aliases)]) }),
    (view.unclear || []).includes(name) && h("div", { className: "notice warn inline-row" },
      h("strong", { textContent: t("حدد جنس الشخصية:", "Set gender:") }),
      ...["male", "female"].map((v) => btn(t(...GENDERS[v]), () => confirmCharacter(name, { gender: v }), { className: "btn sm primary" })),
      btn(t("ليس شخصية", "Not a character"), () => dismissCharacter(name)),
    ),
    voiceCard,
    h("div", { className: "profile-grid" },
      field("arabic_name", "الاسم بالعربية", "Arabic name", h("input", { dir: "auto" })),
      field("gender", "الجنس", "Gender", genderSel),
      field("role", "الدور", "Role", h("input", { dir: "auto" })),
      field("bio", "السلوك وأسلوب الكلام (يقرؤه المترجم)", "Personality & speaking style", h("textarea", { dir: "auto", rows: 2 }), true),
    ),
    h("div", { className: "chips-row" },
      h("strong", { className: "sm-text", textContent: t("المجموعات والمكان:", "Groups & Place:") }),
      originBadge(c, "groups"),
      ...groups.map((g) => h("span", { className: "chip-tag" },
        h("bdi", { dir: "auto", textContent: g }),
        h("button", { type: "button", textContent: "×", onclick: () => setVoice({ groups: groups.filter((x) => x !== g).join(", ") }) }),
      )),
      addGroupSel,
      placeSel,
    ),
    (c.wiki?.length > 0 || c.wiki_url) && h("div", { className: "insp-section" },
      h("h3", { textContent: t("من الويكي", "From Wiki") }),
      c.wiki?.length > 0 && h("dl", { className: "facts-table" }, ...c.wiki.flatMap((f) => [h("dt", { textContent: f.label }), h("dd", { textContent: f.value })])),
      c.wiki_url && h("div", { className: "inline-row" },
        btn(t("فتح صفحة الويكي", "Open wiki page"), () => quietly("open_character_wiki", { name })),
        ltr(c.wiki_url, "path"),
      ),
    ),
    h("h3", { textContent: t("نماذج من كلامه", "Sample dialogue") }),
    saidBox,
  );
  loadSaid(name, c, saidBox);
}

async function loadSaid(name, character, box) {
  let lines = [];
  try {
    if (view.characters[name]) {
      const res = await invoke("rows", { filter: "all", search: "", speaker: name, page: 0, after: null });
      lines = res.rows.slice(0, 5).map((r) => r.entry);
    }
  } catch { /* fallback to samples */ }
  if (!lines.length) lines = (character.samples ?? []).map((source) => ({ source, translation: "" }));
  box.replaceChildren(...(lines.length ? lines.map((line) => h("div", { className: "said-row" },
    h("p", { className: "src-txt", textContent: line.source }),
    h("p", { className: `ar-txt ${line.translation ? "" : "quiet"}`, textContent: line.translation || t("لم يُترجم بعد", "Not translated yet") }),
  )) : [h("p", { className: "quiet sm-text", textContent: t("لا توجد حوارات مسجلة له.", "No dialogue found.") })]));
}

async function dismissCharacter(name) {
  if (!(await ask(t(`إزالة ${iso(name)} من الشخصيات؟`, `Remove ${name} from characters?`), t("إزالة", "Remove")))) return;
  change("dismiss_character", { name });
}

async function retranslateSpeaker(name) {
  if (!activeTranslatorModel()) return go("providers");
  const voice = effectiveAccent(knownCharacter(name), view.accent_assignments);
  let again = 0, fresh = 0;
  try {
    [again, fresh] = await invoke("speaker_work", { name });
  } catch (e) {
    return showError(t("تعذرت قراءة السطور", "Could not inspect lines"), String(e));
  }
  const dialect = accentName(voice.id);
  const msg = !again
    ? t(`سيُترجم ${count(fresh, "line", true)} لـ${iso(name)} بلهجة «${dialect}».`, `${count(fresh, "line")} of ${name} will be translated in "${dialect}".`)
    : t(`ستُعاد ترجمة ${count(again, "line", true)} لـ${iso(name)} بلهجة «${dialect}» (و${number(fresh)} جديدة).`, `${count(again, "line")} of ${name} will be retranslated in "${dialect}" (+${number(fresh)} new).`);
  if (!(await ask(msg, again ? t("إعادة الترجمة", "Retranslate") : t("ترجمة", "Translate")))) return;
  run(t("جارٍ بدء ترجمة الشخصية…", "Starting speaker translation…"), t("تعذر بدء الترجمة", "Could not start translation"), async () => {
    reportClosed = false;
    await invoke("retranslate_speaker", { name });
    await invoke("start_translation", { review: false, only: null, speaker: name });
    go("translate");
  });
}

function showLinesOf(name) {
  $("search").value = "";
  Object.assign(review, { filter: "all", speaker: name, page: 0 });
  go("translate");
}

function renderAssignments() {
  const assigned = view.accent_assignments || {};
  const query = $("group-search").value.trim().toLowerCase();
  const inherited = t(`لهجة اللعبة (${accentName(assigned.default_accent_id)})`, `Game default (${accentName(assigned.default_accent_id)})`);

  const buildList = (cmd, argKey, mapKey, items, listId, summaryId, emptyText) => {
    const map = assigned[mapKey] ?? {};
    const sorted = [...items.values()].sort((a, b) => Boolean(map[b.key]) - Boolean(map[a.key]) || b.members.length - a.members.length || a.name.localeCompare(b.name));
    $(summaryId).replaceChildren(...(sorted.length
      ? [fracNode(sorted.filter((i) => map[i.key]).length, sorted.length)]
      : []));
    const setItem = (k, id) => change(cmd, { [argKey]: k, accentId: id || null });
    const visible = sorted.filter((i) => !query || [i.name, i.summary, ...i.members].join(" ").toLowerCase().includes(query));

    rebuild($(listId), ...(visible.length ? visible.map((item) => toned(h("li", { className: "assign-row" },
      h("div", { className: "assign-meta" },
        h("b", {}, h("bdi", { dir: "auto", textContent: item.name })),
        h("small", { textContent: item.members.length ? listed(item.members.slice(0, 6)) + (item.members.length > 6 ? ` +${item.members.length - 6}` : "") : item.summary }),
      ),
      fillAccents(h("select", { ariaLabel: item.name, onchange: (e) => setItem(item.key, e.target.value) }), map[item.key] ?? "", inherited),
      // Keep 3rd column consistent with empty span when no clear button!
      map[item.key] ? btn("×", () => setItem(item.key, ""), { className: "btn ghost xs", title: t("إلغاء التخصيص", "Clear") }) : h("span"),
    ), map[item.key])) : [h("li", { className: "quiet sm-text", textContent: sorted.length ? t("لا نتائج.", "No matches.") : emptyText })]));
  };

  const groups = new Map(), places = new Map();
  const add = (m, name, extra = {}) => {
    const key = (name || "").trim().toLowerCase();
    if (!key) return null;
    if (!m.has(key)) m.set(key, { key, name: name.trim(), summary: "", members: [], ...extra });
    return m.get(key);
  };
  for (const p of view.knowledge.places || []) add(places, p.name, { summary: p.summary || "" });
  for (const c of view.knowledge.characters || []) {
    for (const g of c.groups ?? []) add(groups, g)?.members.push(c.name);
    add(places, c.place ?? "")?.members.push(c.name);
  }
  Object.keys(assigned.group_accent_ids ?? {}).forEach((g) => add(groups, g));
  Object.keys(assigned.place_accent_ids ?? {}).forEach((p) => add(places, p));

  buildList("set_group_accent", "group", "group_accent_ids", groups, "groups-grid", "groups-summary", t("لا توجد مجموعات بعد.", "No groups yet."));
  buildList("set_place_accent", "place", "place_accent_ids", places, "places-grid", "places-summary", t("لا توجد أماكن بعد.", "No places yet."));
  for (const id of ["group-accent", "place-accent"]) fillAccents($(id), $(id).value || accentList()[0]?.id);
}

/* ---------- 3. TRANSLATE WORKSPACE (Debounced 300ms Edit + Inspector + Token Pills) ---------- */

const STATES = {
  Pending: ["غير مترجم", "Todo"],
  Passed: ["مترجم", "Done"],
  NeedsReview: ["للمراجعة", "Review"],
  Failed: ["فشل", "Failed"],
};
const TYPES = {
  dialogue: ["الحوارات", "Dialogue"],
  items: ["الأدوات والمهام", "Items & quests"],
  menus: ["القوائم والإعدادات", "Menus & UI"],
  names: ["أسماء الشخصيات", "Names"],
  places: ["أسماء الأماكن", "Places"],
  controls: ["أزرار التحكم", "Controls"],
  system: ["النظام والشكر", "System & credits"],
  technical: ["رموز تقنية", "Technical"],
};
const TOKENS = /(\{\{.+?\}\}|\{[^{}]+\}|<[/!a-z][^>]*>|%(?:\d+\$)?[-+#0-9.]*[a-z])/gi;

function extractTokens(source) {
  const found = [];
  (source || "").split(TOKENS).forEach((part, i) => {
    if (i % 2 && part && !found.includes(part)) found.push(part);
  });
  return found;
}

function insertTokenIntoRow(row, token) {
  if (!row?.node || row.locked || busy) return;
  const ta = row.node.querySelector("textarea");
  const start = ta.selectionStart ?? ta.value.length;
  const end = ta.selectionEnd ?? ta.value.length;
  ta.value = ta.value.slice(0, start) + token + ta.value.slice(end);
  ta.focus();
  const pos = start + token.length;
  ta.setSelectionRange(pos, pos);
  scheduleRowEdit(row, { translation: ta.value });
}

function lineVoice(entry) {
  if (entry.accent_override) return { id: entry.accent_override, from: t("تخصيص مباشر لهذا السطر", "Direct line override") };
  const known = knownCharacter(entry.character);
  return effectiveAccent({
    accent: known?.accent || "",
    groups: known?.groups?.length ? known.groups : (entry.groups ?? "").split(",").map((s) => s.trim()).filter(Boolean),
    place: known?.place || entry.place || "",
  }, view.accent_assignments);
}

function rowNode(row) {
  const { entry } = row;
  const sourceP = h("p", { className: "source" });
  entry.source.split(TOKENS).forEach((part, i) => {
    if (!part) return;
    if (i % 2) {
      sourceP.append(h("button", {
        type: "button",
        className: "token-btn",
        textContent: part,
        title: t("اضغط لإدراج الرمز في الترجمة", "Click to insert token into translation"),
        onclick: (e) => { e.stopPropagation(); insertTokenIntoRow(row, part); },
      }));
    } else {
      sourceP.append(part);
    }
  });

  const ta = h("textarea", {
    dir: "rtl",
    lang: "ar",
    spellcheck: false,
    rows: Math.min(4, Math.max(1, Math.ceil((entry.translation || entry.source || "").length / 68))),
    value: entry.translation,
    ariaLabel: `${t("الترجمة", "Translation")}: ${entry.key}`,
    oninput: (e) => scheduleRowEdit(row, { translation: e.target.value }),
  });

  row.node = h("div", { className: "line" },
    h("input", { type: "checkbox", ariaLabel: t("تحديد للترجمة", "Select line"), onchange: (e) => commitRowEdit(row, { selected: e.target.checked }) }),
    h("div", { className: "line-cell" },
      sourceP,
      h("div", { className: "about" },
        h("span", { className: "state" }),
        h("bdi", { className: "who", dir: "auto" }),
        h("span", { className: "tag" }),
        h("span", { textContent: row.type ? t(...TYPES[row.type]) : "" }),
        ltr(entry.key, "key"),
      ),
    ),
    h("div", { className: "line-cell" },
      ta,
      h("div", { className: "row-note" },
        h("p", { dir: "auto" }),
        btn(t("اعتماد ✓", "Accept ✓"), () => acceptRow(row), { className: "btn xs primary accept" }),
        h("div", { className: "answer" },
          h("input", {
            type: "text", dir: "auto",
            placeholder: t("اكتب إجابتك على سؤال الوكيل…", "Type your answer to the agent…"),
            onchange: (e) => commitRowEdit(row, { answer: e.target.value }),
            onkeydown: (e) => { if (e.key === "Enter" && !e.ctrlKey) { e.preventDefault(); answerLine(row, e.target.value); } },
          }),
          btn(t("أعد الترجمة", "Retranslate"), () => answerLine(row, row.node.querySelector(".answer input").value), { className: "btn xs" }),
        ),
      ),
    ),
  );

  row.node.addEventListener("focusin", () => activateRow(row));
  row.node.addEventListener("click", () => activateRow(row));
  updateRow(row);
  return row.node;
}

function updateRow(row) {
  const { entry, node } = row;
  if (!node) return;
  node.dataset.state = entry.status;
  node.querySelector(".state").textContent = entry.redo ? t("تُعاد ترجمته", "Queued redo") : t(...STATES[entry.status]);
  node.querySelector(".who").textContent = entry.character;
  const voiceTag = node.querySelector(".about .tag");
  const { id } = lineVoice(entry);
  voiceTag.textContent = accentName(id);
  toned(voiceTag, id);
  node.querySelector(".row-note p").textContent = entry.status === "Failed"
    ? (row.problem || t("فشل الحصول على رد من الخادم.", "Model returned no answer."))
    : (row.problem ?? "");
  node.querySelector(".accept").hidden = !(entry.status === "NeedsReview" && entry.translation.trim());
  node.querySelector("[type=checkbox]").checked = entry.selected;
  fill(node.querySelector("textarea"), entry.translation);
  node.querySelector(".answer").hidden = !row.question;
  fill(node.querySelector(".answer input"), entry.answer ?? "");
  lockRow(row);
  if (review.active === row) renderInspector(row);
}

function lockRow(row) {
  const locked = busy || row.locked;
  row.node.classList.toggle("locked", row.locked);
  row.node.querySelector("textarea").readOnly = locked;
  row.node.querySelector("[type=checkbox]").disabled = row.node.querySelector(".accept").disabled = locked;
  row.node.querySelector(".answer input").readOnly = locked;
  row.node.querySelector(".answer button").disabled = locked || view.status.running;
}

// 300ms debounced edit_row using Wave 3A lightweight return payload!
function scheduleRowEdit(row, edit) {
  clearTimeout(editTimers.get(row.index));
  const timer = setTimeout(() => {
    editTimers.delete(row.index);
    commitRowEdit(row, edit);
  }, 300);
  editTimers.set(row.index, timer);
}

async function flushRowEdit(row) {
  if (editTimers.has(row.index)) {
    clearTimeout(editTimers.get(row.index));
    editTimers.delete(row.index);
    const text = row.node?.querySelector("textarea")?.value;
    if (text != null) await commitRowEdit(row, { translation: text });
  }
}

async function commitRowEdit(row, edit) {
  try {
    const result = await invoke("edit_row", { index: row.index, edit });
    if ("translation" in edit && row.node?.querySelector("textarea")?.value !== edit.translation) return;
    Object.assign(row, result.row);
    // Apply lightweight counts directly into view.status without full state reload!
    if (result.counts) {
      Object.assign(view.status, result.counts, { dirty: true });
    }
    updateRow(row);
    if (hintFor === row.index && row.entry.status === "Passed") say("");
    renderTopAndCounters();
    // Update filter counts cheaply
    const s = view.status;
    const rest = Math.max(0, s.total - s.passed - s.review - s.failed);
    const vals = [s.total, rest + s.failed, s.review, s.passed];
    all("button b", $("filters")).forEach((b, i) => { b.textContent = number(vals[i]); });
  } catch (error) {
    showError(t("تعذر حفظ التعديل", "Could not save edit"), String(error));
  }
}

async function acceptRow(row) {
  await flushRowEdit(row);
  const text = row.node.querySelector("textarea").value;
  if (row.entry.status === "NeedsReview" && text.trim() && !row.locked) {
    await commitRowEdit(row, { translation: text });
    if (row.entry.status !== "Passed") {
      say(t("أصلح الرموز المحمية المظللة أولاً، ثم اعتمد السطر.", "Fix the highlighted placeholders first, then accept."));
      hintFor = row.index;
      return;
    }
  }
  activateRow(row);
  stepRow(1);
}

async function answerLine(row, answer) {
  if (busy || view.status.running) return;
  if (!answer.trim()) return say(t("اكتب الإجابة أولاً.", "Type your answer first."));
  if (!activeTranslatorModel()) return go("providers");
  await commitRowEdit(row, { answer });
  run("", t("تعذر بدء الترجمة", "Could not start translation"), async () => {
    reportClosed = false;
    await invoke("start_translation", { review: true, only: row.index, speaker: null });
  });
}

function activateRow(row) {
  if (row && review.active === row) return;
  review.active?.node?.classList.remove("active");
  review.active = row;
  if (row?.node) row.node.classList.add("active");
  renderInspector(row);
}

function renderInspector(row) {
  $("insp-empty").hidden = Boolean(row);
  $("insp-content").hidden = !row;
  $("insp-state-badge").hidden = !row;
  if (!row) return;

  const { entry } = row;
  $("insp-state-badge").textContent = t(...STATES[entry.status]);
  $("insp-state-badge").className = `pill ${entry.status === "Passed" ? "ok" : entry.status === "NeedsReview" ? "warn" : entry.status === "Failed" ? "bad" : ""}`;

  fill($("line-character"), entry.character);
  const char = knownCharacter(entry.character);
  $("insp-char-bio").hidden = !char?.bio;
  $("insp-char-bio").textContent = char?.bio || "";
  $("insp-open-char").hidden = !entry.character;

  fillAccents($("line-accent"), entry.accent_override, t("تلقائي (الشخصية ← المجموعة ← المكان ← اللعبة)", "Automatic (character → group → place → game)"));
  const voice = lineVoice(entry);
  $("line-resolved").textContent = accentName(voice.id);
  toned($("line-resolved"), voice.id);
  $("line-resolved-reason").textContent = voice.from;

  const toks = extractTokens(entry.source);
  $("insp-tokens-box").hidden = !toks.length;
  $("insp-tokens").replaceChildren(...toks.map((tok) => h("button", {
    type: "button", className: "token-btn", textContent: tok,
    onclick: () => insertTokenIntoRow(row, tok),
  })));

  $("insp-issues-box").hidden = !row.problem;
  $("insp-issue-text").textContent = row.problem || "";

  $("insp-key").textContent = entry.key;
  $("line-file").textContent = entry.file || "—";
  $("insp-type").textContent = row.type ? t(...TYPES[row.type]) : "—";
}

const rowQuery = () => ({ filter: review.filter, search: $("search").value, speaker: review.speaker || null });
let rowsAsked = 0;

async function loadRows({ page = review.page, after = null, focus = null } = {}) {
  const asked = ++rowsAsked;
  let result;
  try {
    result = await invoke("rows", { ...rowQuery(), page, after });
  } catch (error) {
    return showError(t("تعذرت قراءة السطور", "Could not load rows"), String(error));
  }
  if (asked !== rowsAsked) return;
  const editing = $("lines").contains(document.activeElement) ? review.active?.index : null;
  const top = review.page === result.page && after === null && !focus ? $("lines").scrollTop : 0;
  activateRow(null);
  Object.assign(review, result);
  $("lines").replaceChildren(...review.rows.map(rowNode));
  if (!review.rows.length) {
    $("lines").append(h("div", { className: "empty-state" },
      h("p", {
        className: "quiet",
        textContent: review.filter === "review" && !$("search").value && !review.speaker
          ? t("ممتاز! لا توجد سطور تحتاج مراجعتك حالياً.", "All clear! Nothing needs review right now.")
          : t("لا توجد سطور مطابقة للبحث أو التصفية.", "No matching lines."),
      }),
    ));
  }
  $("lines").scrollTop = top;
  $("page-number").max = review.pages;
  $("page-number").value = review.page + 1;
  $("page-count").textContent = `/ ${number(review.pages)}`;
  renderStatus();

  if (focus === "last") focusRow(review.rows.at(-1));
  else if (focus === "next") focusRow(review.rows.find((r) => r.index > (after ?? -1)) ?? review.rows.at(-1));
  else if (editing !== null) review.rows.find((r) => r.index === editing)?.node?.querySelector("textarea")?.focus({ preventScroll: true });
}

function focusRow(row) {
  if (!row?.node) return;
  row.node.querySelector("textarea").focus({ preventScroll: true });
  row.node.scrollIntoView({ block: "center" });
}

function stepRow(dir) {
  const next = review.rows[review.rows.indexOf(review.active) + dir];
  if (next) focusRow(next);
  else if (dir > 0 && review.active) loadRows({ after: review.active.index, focus: "next" });
  else if (dir < 0 && review.page > 0) loadRows({ page: review.page - 1, focus: "last" });
}

function setFilter(filter, focus) {
  review.filter = filter;
  return loadRows({ page: 0, focus });
}

function renderTypes() {
  rebuild($("types"),
    h("p", { className: "quiet xs-text", textContent: t("الأنواع غير المحددة تبقى بالإنجليزية.", "Unticked categories stay in English.") }),
    ...(view.types || []).map((tp) => {
      const box = h("input", {
        type: "checkbox",
        checked: tp.selected === tp.total,
        indeterminate: tp.selected > 0 && tp.selected < tp.total,
        disabled: busy || view.status.running,
        onchange: async (e) => { await change("select_type", { id: tp.id, selected: e.target.checked }); await loadRows(); },
      });
      return h("label", {}, box, h("span", { textContent: t(...TYPES[tp.id]) }), h("small", { textContent: `${tp.selected}/${tp.total}` }));
    }),
  );
}

/* ---------- 3B. EXTERNAL AGENT PACK WORKSPACE ---------- */

async function copyText(text, arMsg, enMsg) {
  if (!text) return;
  try {
    await navigator.clipboard.writeText(text);
    say(t(arMsg, enMsg));
  } catch {
    say(t("تعذر النسخ إلى الحافظة.", "Clipboard copy unavailable."));
  }
}

async function openPackFolder(path) {
  if (!path) return;
  try {
    await invoke("open_folder", { path });
  } catch (e) {
    showError(t("تعذر فتح المجلد", "Could not open folder"), String(e));
  }
}

async function refreshAgentPackStatus(outDirOverride = null) {
  if (!view?.title && !view?.file_mode) {
    agentPackStatus = null;
    renderAgentPack();
    renderModeChooser();
    return;
  }
  const seq = ++agentPackStatusSeq;
  const customDir = outDirOverride ?? ($("ap-page-out-dir")?.value?.trim() || null);
  try {
    const st = await invoke("agent_pack_status", { outDir: customDir });
    if (seq !== agentPackStatusSeq) return;
    agentPackStatus = st;
    renderAgentPack();
    renderModeChooser();
    renderTopAndCounters();
  } catch {
    if (seq !== agentPackStatusSeq) return;
    agentPackStatus = null;
    renderAgentPack();
    renderModeChooser();
  }
}

const ISSUE_LABELS = {
  empty: ["ترجمة فارغة", "Empty translation"],
  placeholders: ["عدم تطابق الرموز المحمية", "Placeholder mismatch"],
  placeholder_mismatch: ["عدم تطابق الرموز المحمية", "Placeholder mismatch"],
  caption_prefix: ["بادئة الوصف (CC) مفقودة", "Missing caption prefix"],
  model_chatter: ["نص زائد من الوكيل", "Agent chatter"],
  foreign_script: ["حروف غير عربية", "Foreign script"],
  too_long: ["طويلة جداً", "Too long"],
  cut_short: ["مقطوعة / قصيرة جداً", "Cut short"],
  untranslated: ["غير مترجمة", "Untranslated"],
  english_left: ["كلمات إنجليزية متبقية", "Untranslated English"],
  missing_speaker: ["فقدان تعدد المتكلمين", "Missing speaker line"],
  gender: ["عدم تطابق الجنس", "Gender mismatch"],
  wrong_dialect: ["مخالفة اللهجة", "Dialect mismatch"],
  wrong_listener: ["خطاب جنس المخاطَب", "Listener gender"],
  dialect_name: ["ذكر اسم اللهجة", "Dialect name leaked"],
};

function issueLabel(raw) {
  const str = String(raw || "").trim();
  if (!str) return "";
  const [head, ...rest] = str.split(":");
  const key = head.trim().toLowerCase();
  const mapped = ISSUE_LABELS[key];
  const base = mapped ? t(...mapped) : head.replaceAll("_", " ");
  return rest.length ? `${base}: ${rest.join(":")}` : base;
}

function statTile(label, value, cls = "") {
  return h("div", { className: `ap-stat-tile ${cls}`.trim() },
    h("span", { textContent: label }),
    h("bdi", { dir: "ltr", textContent: number(value) }),
  );
}

function renderAgentPack() {
  const page = $("page-agent-pack");
  if (!page || !view) return;
  const { status, scan, title, file_mode, settings } = view;
  const hasProject = Boolean(title || file_mode);
  const extracted = status.total > 0;

  $("ap-empty").hidden = hasProject;
  $("ap-workspace").hidden = !hasProject;

  const headerPill = $("ap-header-pill");
  if (!hasProject) {
    headerPill.hidden = true;
    return;
  }
  headerPill.hidden = false;
  if (extracted) {
    headerPill.className = `pill ${status.passed === status.total ? "ok" : "accent"}`;
    headerPill.textContent = t(
      `${count(status.total, "line")} · ${number(status.passed)} مترجم`,
      `${count(status.total, "line")} · ${number(status.passed)} translated`,
    );
  } else {
    headerPill.className = "pill warn";
    headerPill.textContent = t("بانتظار الاستخراج", "Ready to extract");
  }

  // Stepper state
  const hasExport = Boolean(lastAgentExport || agentPackStatus?.exists);
  const hasImport = Boolean(lastAgentImport || status.passed > 0);
  const s1 = $("ap-step-ind-1"), s2 = $("ap-step-ind-2"), s3 = $("ap-step-ind-3");
  s1.className = `ap-step ${hasExport ? "done" : "active"}`;
  s2.className = `ap-step ${hasImport ? "done" : hasExport ? "active" : ""}`;
  s3.className = `ap-step ${hasImport ? "active" : ""}`;

  // Pre-extraction callout when text hasn't been extracted yet
  const needExtract = !extracted && Boolean(scan);
  $("ap-extract-callout").hidden = !needExtract;
  if (needExtract) {
    const sel = $("ap-source-lang");
    const chosen = $("source-language")?.value || settings.source_lang;
    sel.replaceChildren(...scan.languages.map((l) => option(l.code, l.code)));
    sel.value = scan.languages.some((l) => l.code === chosen) ? chosen : (scan.languages[0]?.code || "");
  }

  // Existing pack detected banner
  const existing = agentPackStatus?.exists ? agentPackStatus : null;
  $("ap-existing-banner").hidden = !existing;
  if (existing) {
    $("ap-existing-summary").textContent = t(
      `${number(existing.shard_count)} ملفات · ${count(existing.total_lines, "line")} (${number(existing.translated_lines)} مترجم داخل الملفات)`,
      `${number(existing.shard_count)} shard(s) · ${count(existing.total_lines, "line")} (${number(existing.translated_lines)} translated in files)`,
    );
    $("ap-existing-path").textContent = existing.pack_dir || existing.default_dir || "";
    const chips = [
      existing.has_instructions && "INSTRUCTIONS.md ✓",
      existing.has_validator && "validate_pack.py ✓",
      existing.has_casting && "casting.json ✓",
      existing.has_characters && "characters.json ✓",
      existing.has_glossary && "glossary.json ✓",
      existing.available_dialects?.length && t(`${number(existing.available_dialects.length)} لهجة`, `${number(existing.available_dialects.length)} dialects`),
    ].filter(Boolean);
    $("ap-existing-chips").replaceChildren(...chips.map((c) => h("span", { className: "pill", textContent: c })));
    $("ap-existing-copy-prompt").hidden = !existing.agent_prompt;
  }

  // Scope dropdown labels with live counts
  const scopeSel = $("ap-page-scope");
  const rest = Math.max(0, status.total - status.passed - status.review - status.failed);
  const scopeOpts = [
    ["untranslated", extracted ? t(`غير المترجمة (${number(status.waiting || (rest + status.failed))})`, `Untranslated (${number(status.waiting || (rest + status.failed))})`) : t("السطور غير المترجمة", "Untranslated lines")],
    ["review", extracted ? t(`تحتاج مراجعة (${number(status.review)})`, `Needs Review (${number(status.review)})`) : t("سطور تحتاج مراجعة (للإصلاح)", "Needs Review (repair)")],
    ["all", extracted ? t(`كل السطور المحددة (${number(status.selected ?? status.total)})`, `All selected (${number(status.selected ?? status.total)})`) : t("كل السطور المحددة", "All selected lines")],
  ];
  const curScope = scopeSel.value || "untranslated";
  scopeSel.replaceChildren(...scopeOpts.map(([v, label]) => option(v, label)));
  scopeSel.value = curScope;

  // Destination folder hint & reset button
  const defaultDir = agentPackStatus?.default_dir || view.agent_pack_dir || "";
  const customDirVal = $("ap-page-out-dir").value.trim();
  $("ap-page-reset-out").hidden = !customDirVal;
  $("ap-default-dir-hint").replaceChildren(
    ...(defaultDir ? [t("المجلد الافتراضي: ", "Default folder: "), ltr(defaultDir, "path")] : []),
  );

  // Export CTA button text
  $("ap-page-export-btn").textContent = !extracted && scan
    ? t("استخراج النصوص وتصدير حزمة الوكيل", "Extract Text & Export Agent Pack")
    : hasExport
      ? t("إعادة تصدير حزمة الوكيل", "Re-export Agent Pack")
      : t("تصدير حزمة الوكيل الآن", "Export Agent Pack");

  // Export Result Panel (shows fresh export OR existing pack from disk!)
  const shownExport = lastAgentExport || (existing ? {
    out_dir: existing.pack_dir || existing.default_dir,
    shard_count: existing.shard_count,
    total_lines: existing.total_lines,
    file_count: existing.total_export_files,
    dialects: existing.dialects || [],
    available_dialects: existing.available_dialects || [],
    categories: [],
    agent_prompt: existing.agent_prompt || "",
    needs_casting: existing.needs_casting,
    has_validator: existing.has_validator,
    has_instructions: existing.has_instructions,
    fromExisting: true,
  } : null);

  const expBox = $("ap-page-export-result");
  expBox.hidden = !shownExport;
  if (shownExport) {
    $("ap-exp-headline").textContent = shownExport.fromExisting
      ? t("بيانات الحزمة الموجودة على القرص", "Saved Agent Pack Ready")
      : t("تم تصدير حزمة الوكيل بنجاح ✓", "Agent Pack Exported Successfully ✓");
    const castPill = $("ap-exp-casting-pill");
    castPill.className = `pill ${shownExport.needs_casting ? "warn" : "ok"}`;
    castPill.textContent = shownExport.needs_casting
      ? t("الوكيل سيقترح اللهجات ويسألك أولاً", "Agent will propose dialects first")
      : t("الشخصيات واللهجات جاهزة", "Cast & dialects included");

    $("ap-exp-stats").replaceChildren(
      statTile(t("ملفات TSV", "TSV Shards"), shownExport.shard_count),
      statTile(t("إجمالي السطور", "Total Lines"), shownExport.total_lines),
      statTile(t("ملفات الحزمة", "Pack Files"), shownExport.file_count || shownExport.shard_count),
      statTile(t("اللهجات المتاحة", "Dialects"), (shownExport.available_dialects?.length || shownExport.dialects?.length || 0)),
    );

    const catChips = (shownExport.categories || []).map((c) => {
      const label = TYPES[c.id] ? t(...TYPES[c.id]) : c.id;
      return h("span", { className: "pill", textContent: `${label}: ${number(c.count)}` });
    });
    const extraChips = [
      shownExport.has_instructions && h("span", { className: "pill ok", textContent: "INSTRUCTIONS.md ✓" }),
      shownExport.has_validator && h("span", { className: "pill ok", textContent: "validate_pack.py ✓" }),
    ].filter(Boolean);
    $("ap-exp-categories").replaceChildren(...catChips, ...extraChips);
    $("ap-exp-path").textContent = shownExport.out_dir || "";

    const prompt = shownExport.agent_prompt || "";
    $("ap-prompt-box").hidden = !prompt;
    $("ap-prompt-preview").textContent = prompt;
  }

  // Step 2: Upload / Import controls
  const knownPackDir = lastAgentExport?.out_dir || (existing ? (existing.pack_dir || existing.default_dir) : "");
  $("ap-page-import-last").hidden = !knownPackDir;
  $("ap-last-folder-hint").hidden = !knownPackDir;
  $("ap-last-folder-hint").textContent = knownPackDir;
  $("ap-page-import-folder").classList.toggle("primary", !knownPackDir);

  // Import Validation & Summary Panel
  const impBox = $("ap-page-import-result");
  impBox.hidden = !lastAgentImport;
  if (lastAgentImport) {
    const r = lastAgentImport;
    const clean = r.needs_review === 0 && !(r.warnings?.length);
    const banner = $("ap-imp-banner");
    banner.className = `notice ${clean ? "ok" : "warn"}`;
    banner.textContent = clean
      ? t(`تم استيراد ${count(r.imported, "line")} بنجاح واجتازت كلها فحص الجودة ✓`, `Imported ${count(r.imported, "line")} — all passed Studio QA ✓`)
      : t(`تم استيراد ${count(r.imported, "line")}: ${number(r.passed)} معتمدة و${number(r.needs_review)} تحتاج مراجعة.`, `Imported ${count(r.imported, "line")}: ${number(r.passed)} passed, ${number(r.needs_review)} need review.`);

    $("ap-imp-stats").replaceChildren(
      statTile(t("تم الاستيراد", "Imported"), r.imported),
      statTile(t("معتمد (QA ✓)", "Passed QA"), r.passed, "ok"),
      statTile(t("للمراجعة", "Needs Review"), r.needs_review, r.needs_review ? "warn" : ""),
      statTile(t("متخطى", "Skipped"), r.skipped),
    );

    const metaChips = [];
    if (r.characters_updated > 0) metaChips.push(h("span", { className: "pill accent", textContent: t(`شخصيات محدّثة: ${number(r.characters_updated)}`, `Characters updated: ${number(r.characters_updated)}`) }));
    if (r.glossary_updated) metaChips.push(h("span", { className: "pill accent", textContent: t("المسرد محدّث ✓", "Glossary merged ✓") }));
    if (r.casting_updated) metaChips.push(h("span", { className: "pill accent", textContent: t("توزيع اللهجات محدّث ✓", "Dialect casting merged ✓") }));
    $("ap-imp-meta").hidden = !metaChips.length;
    $("ap-imp-meta").replaceChildren(...metaChips);

    const issueEntries = Object.entries(r.issue_counts || {});
    $("ap-imp-issues").hidden = !issueEntries.length;
    $("ap-imp-issues").replaceChildren(...issueEntries.map(([k, v]) => h("span", { className: "pill warn", textContent: `${issueLabel(k)}: ${number(v)}` })));

    const flagged = r.flagged_lines || [];
    $("ap-imp-flagged-box").hidden = !flagged.length;
    if (flagged.length) {
      $("ap-imp-flagged-title").textContent = t(
        `السطور التي تحتاج مراجعة (${number(r.flagged_total || flagged.length)})`,
        `Flagged lines needing review (${number(r.flagged_total || flagged.length)})`,
      );
      $("ap-imp-flagged-list").replaceChildren(...flagged.map((f) => h("li", {},
        h("div", { className: "ap-flagged-top" },
          ltr(f.key, "mono-num"),
          h("span", { className: "pill warn", textContent: (f.issues || []).map(issueLabel).join(t("، ", ", ")) }),
        ),
        h("span", { dir: "rtl", textContent: f.translation || "" }),
      )));
    }

    const warnings = r.warnings || [];
    $("ap-imp-warnings-box").hidden = !warnings.length;
    if (warnings.length) {
      $("ap-imp-warnings-title").textContent = t(`تحذيرات الاستيراد (${number(warnings.length)})`, `Import warnings (${number(warnings.length)})`);
      $("ap-imp-warnings-list").replaceChildren(...warnings.map((w) => h("li", { textContent: w })));
    }
  }

  // Smooth Next Steps Continuation Bar
  const showNext = Boolean(lastAgentImport || status.passed > 0 || status.review > 0);
  $("ap-next-steps").hidden = !showNext;
  if (showNext) {
    $("ap-next-summary").textContent = status.review > 0
      ? t(
        `لديك ${number(status.passed)} سطر معتمد و${number(status.review)} سطر للمراجعة — راجعها أو انتقل مباشرة للبناء والنشر.`,
        `You have ${number(status.passed)} passed lines and ${number(status.review)} flagged for review — review them or proceed to build and publish.`,
      )
      : t(
        `لديك ${count(status.passed, "line")} جاهزة — يمكنك استعراضها في المحرر أو تثبيتها ونشرها مباشرة.`,
        `${count(status.passed, "line")} ready — inspect in the editor or jump straight to direct install & publish.`,
      );
    $("ap-go-review").hidden = !(status.review > 0);
    $("ap-go-review").textContent = t(`مراجعة السطور (${number(status.review)})`, `Review Flagged (${number(status.review)})`);
    $("ap-go-cast").hidden = Boolean(file_mode);
    $("ap-go-publish").hidden = Boolean(file_mode);
    $("ap-go-publish").disabled = !(status.passed > 0);
  }
}

async function exportAgentPackFromPage() {
  if (busy) return;
  if (view.status.total === 0 && view.scan) {
    const lang = $("ap-source-lang")?.value || $("source-language")?.value;
    if (!lang) return;
    if ($("source-language")) $("source-language").value = lang;
    await run(t("جارٍ استخراج نصوص اللعبة…", "Extracting game text…"), t("تعذر الاستخراج", "Extraction failed"), async () => {
      view = await invoke("extract_text", { language: lang });
      review.page = 0;
    });
    if (!view?.status?.total) return;
  }

  const shardLines = clamp($("ap-page-shard-lines").value, 20, 1000);
  const outDir = $("ap-page-out-dir").value.trim() || null;
  const scope = $("ap-page-scope").value || "untranslated";
  const includeAllDialects = $("ap-page-all-dialects").checked;

  const shardLabel = (n) => n === 1 ? t("ملف واحد", "1 shard") : n === 2 ? t("ملفان", "2 shards") : t(`${number(n)} ملفات`, `${number(n)} shards`);
  await run(t("جارٍ تصدير حزمة الوكيل الخارجي…", "Exporting External Agent Pack…"), t("تعذر تصدير حزمة الوكيل", "Agent Pack export failed"), async () => {
    const res = await invoke("export_agent_pack", { outDir, shardLines, scope, includeAllDialects });
    lastAgentExport = res;
    say(t(
      `تم التصدير: ${shardLabel(res.shard_count)} (${count(res.total_lines, "line")}) ✓`,
      `Exported ${shardLabel(res.shard_count)} (${count(res.total_lines, "line")}) ✓`,
    ));
  });
  await refreshAgentPackStatus(lastAgentExport?.out_dir || null);
}

async function importAgentPackByPath(packPath) {
  if (!packPath || busy) return;
  if (view.status.total === 0 && view.scan) {
    const lang = $("ap-source-lang")?.value || $("source-language")?.value || view.settings?.source_lang;
    if (lang) {
      if ($("source-language")) $("source-language").value = lang;
      await run(t("جارٍ استخراج نصوص اللعبة قبل الاستيراد…", "Extracting game text before import…"), t("تعذر الاستخراج", "Extraction failed"), async () => {
        view = await invoke("extract_text", { language: lang });
        review.page = 0;
      });
      if (!view?.status?.total) return;
    }
  }
  await run(t("جارٍ استيراد وفحص نتائج الوكيل…", "Importing & validating Agent Pack…"), t("تعذر الاستيراد", "Agent Pack import failed"), async () => {
    const res = await invoke("import_agent_pack", { packPath });
    lastAgentImport = res;
    if (res.status) Object.assign(view.status, res.status);
    say(t(
      `تم الاستيراد: ${number(res.imported)} سطر (${number(res.passed)} معتمدة، ${number(res.needs_review)} للمراجعة) ✓`,
      `Imported ${number(res.imported)} lines (${number(res.passed)} passed, ${number(res.needs_review)} review) ✓`,
    ));
  });
  await refreshAgentPackStatus();
}

/* ---------- 4. GLOBAL DIALECT LIBRARY (ALWAYS ACCESSIBLE, COMPACT CHIPS + TABLES) ---------- */

function cloneProfile(p) {
  return JSON.parse(JSON.stringify(p));
}

function renderDialectLibrary() {
  const lib = view.accents_library || { accents: [], broken_files: [], accent_folder: view.accent_folder || "" };
  $("accent-folder").textContent = lib.accent_folder || view.accent_folder || "";

  const broken = lib.broken_files || [];
  $("broken-accents-alert").hidden = !broken.length;
  $("broken-accents-list").replaceChildren(...broken.map((b) => h("li", { textContent: `${b.file_name}: ${b.error}` })));

  const items = accentLibraryItems();
  const query = $("dialect-search").value.trim().toLowerCase();
  const filtered = items.filter((it) => !query || [it.profile.id, it.profile.name, it.profile.summary].join(" ").toLowerCase().includes(query));

  if (!items.some((it) => it.profile.id === selectedDialectId)) {
    selectedDialectId = view.accent_assignments?.default_accent_id || items[0]?.profile.id || "";
    dialectDraft = null;
    dialectDirty = false;
  }

  const defaultId = view.accent_assignments?.default_accent_id;
  rebuild($("accents"), ...filtered.map((it) => {
    const p = it.profile;
    const itemBtn = toned(h("button", { type: "button", className: "dialect-item", onclick: () => selectDialect(p.id) },
      h("div", { className: "dialect-item-top" },
        h("b", { textContent: accentName(p.id) }),
        it.validation_issues?.length > 0 && h("span", { className: "pill bad", textContent: `${it.validation_issues.length}!` }),
      ),
      h("div", { className: "dialect-item-badges" },
        p.id === defaultId && view.title && h("span", { className: "pill accent", textContent: t("افتراضي اللعبة", "Game default") }),
        it.is_modified && h("span", { className: "pill warn", textContent: t("معدّلة", "Modified") }),
        it.is_custom && !it.is_bundled && h("span", { className: "pill ok", textContent: t("مخصّصة", "Custom") }),
        it.is_bundled && !it.is_modified && h("span", { className: "pill", textContent: t("مدمجة", "Bundled") }),
      ),
    ), p.id);
    if (p.id === selectedDialectId) itemBtn.setAttribute("aria-current", "true");
    return h("li", {}, itemBtn);
  }));

  if (!dialectDraft && selectedDialectId) {
    const found = items.find((it) => it.profile.id === selectedDialectId);
    if (found) dialectDraft = cloneProfile(found.profile);
  }
  renderDialectEditor();
}

function selectDialect(id) {
  selectedDialectId = id;
  const found = accentLibraryItems().find((it) => it.profile.id === id);
  dialectDraft = found ? cloneProfile(found.profile) : null;
  dialectDirty = false;
  renderDialectLibrary();
}

function renderDialectEditor() {
  const item = accentLibraryItems().find((it) => it.profile.id === selectedDialectId);
  if (!item || !dialectDraft) {
    $("dialect-editor").hidden = true;
    return;
  }
  $("dialect-editor").hidden = false;
  const p = dialectDraft;

  $("de-name").textContent = p.name || p.id;
  $("de-id").textContent = p.id;
  $("de-origin-badge").textContent = item.is_modified ? t("مدمجة (معدّلة)", "Bundled (Modified)")
    : item.is_custom && !item.is_bundled ? t("مخصّصة", "Custom")
    : t("مدمجة", "Bundled");
  const issues = item.validation_issues || [];
  $("de-valid-badge").textContent = issues.length ? t(`${number(issues.length)} ملاحظة`, `${number(issues.length)} issues`) : t("سليمة ✓", "Valid ✓");
  $("de-valid-badge").className = `pill ${issues.length ? "bad" : "ok"}`;
  $("de-validation-box").hidden = !issues.length;
  $("de-validation-box").textContent = issues.join(" · ");

  const isDef = p.id === view.accent_assignments?.default_accent_id;
  $("de-make-default").hidden = !view.title;
  $("de-make-default").disabled = isDef;
  $("de-make-default").textContent = isDef ? t("افتراضي اللعبة ✓", "Game default ✓") : t("تعيين كافتراضي للعبة", "Set as game default");
  $("de-reset").hidden = !item.is_modified;
  $("de-delete").hidden = !(item.is_custom && !item.is_bundled);

  all("#de-tabs [role=tab]").forEach((b) => (b.ariaSelected = String(b.dataset.dtab === dialectTab)));
  all(".dtab").forEach((d) => (d.hidden = d.id !== `dtab-${dialectTab}`));

  $("de-lex-count").textContent = number((p.lexicon || []).length);
  $("de-ex-count").textContent = number((p.examples || []).length);

  fill($("de-field-name"), p.name);
  fill($("de-field-summary"), p.summary);
  fill($("de-field-guidance"), p.system_guidance);

  // Compact wrapped chips for markers, forbidden, preferred_phrases, avoid_phrases
  for (const key of ["markers", "forbidden", "preferred_phrases", "avoid_phrases"]) {
    const arr = p[key] || [];
    $(`chips-${key}`).replaceChildren(...arr.map((val, idx) => h("span", { className: "chip-tag" },
      h("span", { textContent: val }),
      h("button", { type: "button", textContent: "×", onclick: () => { p[key].splice(idx, 1); dialectDirty = true; renderDialectEditor(); } }),
    )));
  }

  // Grammar rules compact rows
  $("chips-grammar").replaceChildren(...(p.grammar || []).map((val, idx) => h("div", { className: "rule-item" },
    h("span", { textContent: val }),
    btn("×", () => { p.grammar.splice(idx, 1); dialectDirty = true; renderDialectEditor(); }, { className: "btn ghost xs" }),
  )));

  // Structured Lexicon table
  $("de-lex-body").replaceChildren(...(p.lexicon || []).map((entry, idx) => h("tr", {},
    h("td", {}, h("input", { dir: "ltr", value: entry.en || "", onchange: (e) => { entry.en = e.target.value; dialectDirty = true; } })),
    h("td", {}, h("input", { dir: "rtl", value: entry.msa || "", onchange: (e) => { entry.msa = e.target.value; dialectDirty = true; } })),
    h("td", {}, h("input", { dir: "rtl", value: entry.to || "", onchange: (e) => { entry.to = e.target.value; dialectDirty = true; } })),
    h("td", { className: "col-act" }, btn("×", () => { p.lexicon.splice(idx, 1); dialectDirty = true; renderDialectEditor(); }, { className: "btn ghost xs" })),
  )));

  // Structured Examples cards
  $("de-ex-list").replaceChildren(...(p.examples || []).map((ex, idx) => h("div", { className: "ex-edit-card" },
    h("input", { dir: "ltr", value: ex.source || "", placeholder: "English source", onchange: (e) => { ex.source = e.target.value; dialectDirty = true; } }),
    h("input", { dir: "rtl", value: ex.target || "", placeholder: t("الترجمة باللهجة", "Dialect target"), onchange: (e) => { ex.target = e.target.value; dialectDirty = true; } }),
    h("input", { dir: "auto", value: ex.note || "", placeholder: t("ملاحظة (اختياري)", "Note"), onchange: (e) => { ex.note = e.target.value || null; dialectDirty = true; } }),
    btn("×", () => { p.examples.splice(idx, 1); dialectDirty = true; renderDialectEditor(); }, { className: "btn ghost xs" }),
  )));
}

async function applyAccentsPayload(payload, toastMsg) {
  view.accents_library = payload;
  view.accents = (payload.accents || []).map((a) => a.profile);
  const found = payload.accents.find((a) => a.profile.id === selectedDialectId);
  if (found) dialectDraft = cloneProfile(found.profile);
  else {
    selectedDialectId = payload.accents[0]?.profile.id || "";
    dialectDraft = payload.accents[0] ? cloneProfile(payload.accents[0].profile) : null;
  }
  dialectDirty = false;
  render();
  if (toastMsg) say(toastMsg);
}

/* ---------- 5. PROVIDERS, MULTI-KEY POOL & MODEL ROLES ---------- */

function renderProviders() {
  const providers = view.prefs.providers || [];
  if (!providers.some((p) => p.id === selectedProviderId)) {
    selectedProviderId = translatorTarget().provider_id || providers[0]?.id || "";
  }

  // Model Roles Bar
  const roles = view.prefs.roles;
  const fillProvSel = (sel, val, allowInherit) => {
    sel.replaceChildren(
      ...(allowInherit ? [option("", t("تلقائي (نفس المترجم)", "Same as Translator")), option("__off__", t("معطّل", "Disabled"))] : []),
      ...providers.map((p) => option(p.id, p.name)),
    );
    sel.value = val;
  };
  const fillDatalist = (dl, provId) => {
    const prov = providerById(provId);
    dl.replaceChildren(...(prov?.cached_models || []).map((m) => option(m, m)));
  };

  fillProvSel($("role-tr-prov"), roles.translator.provider_id, false);
  fill($("role-tr-model"), roles.translator.model);
  fillDatalist($("dl-tr-models"), roles.translator.provider_id);

  const fxVal = roles.fixer ? roles.fixer.provider_id : "";
  fillProvSel($("role-fx-prov"), fxVal, true);
  fill($("role-fx-model"), roles.fixer?.model || "");
  $("role-fx-model").disabled = $("role-fx-prov").value === "" || $("role-fx-prov").value === "__off__";
  fillDatalist($("dl-fx-models"), roles.fixer?.provider_id || roles.translator.provider_id);

  const drVal = roles.director ? roles.director.provider_id : "";
  fillProvSel($("role-dr-prov"), drVal, true);
  fill($("role-dr-model"), roles.director?.model || "");
  $("role-dr-model").disabled = $("role-dr-prov").value === "" || $("role-dr-prov").value === "__off__";
  fillDatalist($("dl-dr-models"), roles.director?.provider_id || roles.translator.provider_id);

  $("role-translate-only-note").hidden = !translationOnly(activeTranslatorModel());

  // Provider Rail
  rebuild($("provider-list"), ...providers.map((p) => {
    const activeKeys = (p.keys || []).filter((k) => k.enabled).length;
    const isLocal = p.kind === "lm_studio" || p.kind === "ollama";
    const statusCls = isLocal || activeKeys > 0 ? "on" : "warn";
    const item = h("button", { type: "button", className: "prov-item", onclick: () => { selectedProviderId = p.id; $("pv-test-result").hidden = true; renderProviders(); } },
      h("div", { className: "prov-item-info" },
        h("b", { textContent: p.name }),
        h("small", { textContent: isLocal ? t("محلي", "Local") : t(`${number(activeKeys)} مفتاح مفعّل`, `${number(activeKeys)} active key(s)`) }),
      ),
      h("i", { className: `status-dot ${statusCls}` }),
    );
    if (p.id === selectedProviderId) item.setAttribute("aria-current", "true");
    return h("li", {}, item);
  }));

  // Provider Detail Pane
  const pv = providerById(selectedProviderId);
  if (!pv) return;
  $("pv-heading").textContent = pv.name;
  $("pv-id").textContent = pv.id;
  $("pv-delete").disabled = providers.length <= 1;

  fill($("pv-name"), pv.name);
  $("pv-kind").value = pv.kind;
  fill($("pv-url"), pv.base_url);
  fill($("pv-rpm"), String(pv.rate_limit_rpm ?? 0));
  fill($("pv-timeout"), String(pv.timeout_secs ?? 120));
  fill($("pv-workers"), String(pv.default_workers ?? 4));
  fill($("pv-max-tokens"), String(pv.max_tokens ?? 8192));

  // Keys Pool Table
  const keys = pv.keys || [];
  $("pv-keys-body").replaceChildren(...(keys.length ? keys.map((k) => h("tr", {},
    h("td", { textContent: k.label || "Key" }),
    h("td", {}, ltr(`••••${k.last4 || "????"}`, "mono-num")),
    h("td", {}, h("input", {
      type: "checkbox",
      checked: k.enabled,
      onchange: (e) => change("toggle_provider_key", { providerId: pv.id, keyId: k.id, enabled: e.target.checked }),
    })),
    h("td", { className: "col-act" }, btn("×", () => deleteProviderKey(pv.id, k.id), { className: "btn ghost xs" })),
  )) : [h("tr", {}, h("td", { colSpan: 4, className: "quiet sm-text", textContent: t("لا توجد مفاتيح محفوظة لهذا المزوّد.", "No keys saved for this provider.") }))]));

  // Cached Models Chips
  const filter = $("pv-model-filter").value.trim().toLowerCase();
  const models = (pv.cached_models || []).filter((m) => !filter || m.toLowerCase().includes(filter));
  $("pv-models-chips").replaceChildren(...(models.length ? models.map((m) => {
    const isTr = roles.translator.provider_id === pv.id && roles.translator.model === m;
    return h("button", {
      type: "button",
      className: `model-chip-item ${isTr ? "active" : ""}`,
      title: t("اضغط لتعيينه كمترجم أساسي", "Click to assign as Translator model"),
      onclick: () => saveModelRoles({ ...roles, translator: { provider_id: pv.id, model: m } }),
    }, ltr(m));
  }) : [h("span", { className: "quiet sm-text", textContent: t("اضغط «جلب النماذج» لتحميل القائمة المتاحة.", "Click Fetch models to load available models.") })]));
}

async function saveModelRoles(nextRoles) {
  await change("set_model_roles", { roles: nextRoles });
}

async function deleteProviderKey(providerId, keyId) {
  if (!(await ask(t("حذف هذا المفتاح من مخزن بيانات الاعتماد؟", "Delete this API key from Credential Manager?"), t("حذف", "Delete")))) return;
  change("delete_provider_key", { providerId, keyId });
}

/* ---------- 6. PUBLISH PAGE ---------- */

function renderPublish() {
  const { scan, settings, status, title } = view;
  const form = $("pack-form");
  $("pack-empty").hidden = Boolean(title);
  form.hidden = !title;
  if (!title) return;

  form.querySelector("[value=project]").disabled = !scan;
  const source = scan && packFrom !== "files" ? "project" : "files";
  form.querySelector(`[value=${source}]`).checked = true;
  $("pack-files").hidden = source !== "files";
  $("file-list").replaceChildren(...(view.pack_files || []).map((p) => h("li", { textContent: p })));
  $("originals-line").hidden = !view.originals_dir;
  $("originals-path").textContent = view.originals_dir ?? "";

  $("pack-lines").textContent = status.passed
    ? t(`${count(status.passed, "line")} جاهزة للنشر (سطور المراجعة مستبعدة).`, `${count(status.passed, "line")} ready to pack (review lines excluded).`)
    : t("لم يُترجم أي سطر بعد.", "No translated lines yet.");

  for (const name of ["title", "locale", "release", "shape_width"]) fill(form.elements[name], settings[name]);
  $("install-options").hidden = source !== "project";
  $("no-font-note").hidden = !(scan && !scan.fonts && /unity|godot/i.test(scan.engine));

  if (scan) {
    const shipped = scan.languages.map((l) => l.code);
    const added = scan.new_language ? [...new Set([scan.target, settings.target_lang, "ar"])].filter((c) => c && !shipped.includes(c)) : [];
    form.elements.target_lang.replaceChildren(
      ...added.map((c) => option(c, t(`لغة جديدة: ${c}`, `New language: ${c}`))),
      ...shipped.map((c) => option(c, t(`استبدال ${c}`, `Replace ${c}`))),
    );
    form.elements.target_lang.value = settings.target_lang;
    $("slot-note").textContent = scan.new_language ? "" : t("هذه اللعبة لا تقبل إضافة لغة جديدة؛ تحل العربية مكان اللغة المختارة.", "This game does not support adding a new language slot.");
    form.elements.shape.checked = settings.shape;
    $("width-field").hidden = !settings.shape;
    form.elements.replace_font.checked = settings.replace_font;
    $("font-field").hidden = !scan.fonts;
  }

  // Readiness Checklist (Always above the fold!)
  $("pub-checklist").replaceChildren(
    h("li", {}, h("span", { textContent: t("سطور معتمدة", "Passed lines") }), h("bdi", { dir: "ltr", className: status.passed ? "ok" : "warn", textContent: number(status.passed) })),
    h("li", {}, h("span", { textContent: t("تحتاج مراجعة (مستبعدة)", "Needs review (excluded)") }), h("bdi", { dir: "ltr", className: status.review ? "warn" : "ok", textContent: number(status.review) })),
    h("li", {}, h("span", { textContent: t("مكان التثبيت", "Target slot") }), ltr(settings.target_lang || "ar")),
    h("li", {}, h("span", { textContent: t("الإصدار", "Release") }), ltr(settings.release || "1.0.0")),
  );

  fill($("catalog-url"), view.prefs.catalog_url);
  $("token-note").textContent = view.catalog_token_saved
    ? t("يوجد رمز نشر مهيّأ؛ اتركه فارغاً لاستخدامه.", "A publish token is configured; leave blank to reuse.")
    : t("أدخل رمز النشر مرة واحدة ليُحفظ للرفع بضغطة واحدة.", "Enter your publish token once to save it for 1-click uploads.");
  updateCatalogStatus(Boolean(view.catalog_token_saved || $("catalog-token").value.trim()));
  renderUploadResult();
  renderInstallStatus();
}

function effectiveCatalogUrl() {
  const raw = (view?.prefs?.catalog_url || "").trim().replace(/\/+$/, "");
  if (!raw || raw.toLowerCase() === "http://127.0.0.1:3000") {
    return "https://game-localization-studio.vercel.app";
  }
  return raw;
}

function updateCatalogStatus(hasToken) {
  const urlNode = $("catalog-status-url");
  const textNode = $("catalog-status-text");
  const dotNode = $("catalog-status-dot");
  if (!urlNode || !textNode || !dotNode) return;
  urlNode.textContent = effectiveCatalogUrl();
  dotNode.className = `status-dot ${hasToken ? "on" : "warn"}`;
  textNode.textContent = hasToken
    ? t("جاهز للرفع بضغطة واحدة", "Ready for 1-click upload")
    : t("يلزم رمز النشر (اضغط للتهيئة)", "Publish token needed (click to set)");
  if (hasToken && $("upload-blocked")) {
    $("upload-blocked").hidden = true;
    $("upload-blocked").textContent = "";
  }
}

function renderUploadResult() {
  const box = $("upload-result");
  if (!box) return;
  if (!lastUploadInfo) {
    box.hidden = true;
    box.replaceChildren();
    return;
  }
  const { pack, liveUrl } = lastUploadInfo;
  box.replaceChildren(
    h("strong", {
      textContent: t(
        `تم النشر ✓ — الإصدار v${pack.latest_version} (${iso(pack.title)})`,
        `Published ✓ — v${pack.latest_version} (${pack.title})`,
      ),
    }),
    h("div", { className: "upload-result-url" },
      ltr(liveUrl, "path"),
      btn(t("نسخ الرابط", "Copy link"), async () => {
        try {
          await navigator.clipboard.writeText(liveUrl);
          say(t("نُسخ رابط المكتبة.", "Library link copied."));
        } catch {
          say(t("تعذر النسخ إلى الحافظة.", "Clipboard copy unavailable."));
        }
      }, { className: "btn xs" }),
    ),
  );
  box.hidden = false;
}

async function refreshInstallStatus() {
  if (!view?.title || view.file_mode) {
    installStatus = null;
    renderInstallStatus();
    return;
  }
  const seq = ++installStatusSeq;
  try {
    const st = await invoke("game_install_status");
    if (seq !== installStatusSeq) return;
    installStatus = st;
    renderInstallStatus();
    sync();
  } catch (err) {
    if (seq !== installStatusSeq) return;
    installStatus = { has_game_folder: false, installed: false, broken: false, backup_files: 0, packs: [], error: String(err) };
    renderInstallStatus();
    sync();
  }
}

function renderInstallStatus() {
  const hasProject = Boolean(view?.title && !view.file_mode);
  const st = installStatus;

  const badgeInfo = () => {
    if (!hasProject || !st) {
      return { text: t("جارٍ الفحص…", "Checking…"), cls: "pill", meta: "" };
    }
    if (!st.has_game_folder) {
      return {
        text: t("مجلد اللعبة غير محدد", "No game folder"),
        cls: "pill warn",
        meta: t("اختر مجلد اللعبة من «المشاريع» لتفعيل التثبيت المباشر.", "Choose a game folder in Projects to enable direct install."),
      };
    }
    if (st.error) {
      return {
        text: t("سجل التثبيت تالف", "Install record error"),
        cls: "pill bad",
        meta: st.error,
      };
    }
    if (st.installed) {
      const pack = st.packs?.[0];
      const info = pack ? `${pack.locale} · ${pack.release}` : "";
      const backups = t(`النسخ الاحتياطية: ${count(st.backup_files, "file")}`, `Backups: ${count(st.backup_files, "file")}`);
      if (st.broken) {
        return {
          text: t("ملفات اللعبة تغيّرت", "Game files changed"),
          cls: "pill warn",
          meta: listed([info, backups, t("استعد الأصل أو أعد التثبيت", "Restore or reinstall")]),
        };
      }
      return {
        text: t("مثبّت على اللعبة", "Installed"),
        cls: "pill ok",
        meta: listed([info, backups]),
      };
    }
    return {
      text: t("غير مثبّت", "Not installed"),
      cls: "pill",
      meta: st.backup_files > 0
        ? t(`النسخ الاحتياطية المحفوظة: ${count(st.backup_files, "file")}`, `Saved backups: ${count(st.backup_files, "file")}`)
        : t("جاهز للتثبيت المباشر مع نسخ احتياطي تلقائي.", "Ready for direct install with automatic verified backup."),
    };
  };

  const info = badgeInfo();

  // Projects card compact bar (hide before extraction unless already installed / backed up)
  const projBar = $("proj-install-bar");
  const showProjInstall = hasProject && (view.status.passed > 0 || st?.installed || st?.backup_files > 0);
  if (projBar) {
    projBar.hidden = !showProjInstall;
    if (showProjInstall) {
      $("proj-inst-badge").textContent = info.text;
      $("proj-inst-badge").className = info.cls;
      $("proj-inst-meta").textContent = info.meta;
      $("proj-btn-install").textContent = st?.installed
        ? t("تحديث التثبيت المباشر", "Reinstall to game")
        : t("تثبيت مباشر على اللعبة", "Install directly to game");
      $("proj-btn-restore").hidden = !st?.installed && !(st?.backup_files > 0);
    }
  }

  // Publish sticky sidebar box
  if ($("pub-inst-badge")) {
    $("pub-inst-badge").textContent = info.text;
    $("pub-inst-badge").className = info.cls;
    $("pub-inst-meta").textContent = info.meta;
    $("install-direct-pack").textContent = st?.installed
      ? t("تحديث الترجمة المثبّتة على اللعبة", "Update installed translation in game")
      : t("تثبيت الترجمة مباشرة على اللعبة", "Install directly to game");
    $("restore-direct-pack").hidden = !st?.installed && !(st?.backup_files > 0);
    $("reset-install-record").hidden = !st?.error;
    const resBox = $("pub-inst-result");
    resBox.hidden = !lastInstallMsg;
    if (lastInstallMsg) {
      resBox.className = `notice sm-text ${lastInstallMsg.ok ? "ok" : "danger"}`;
      resBox.textContent = lastInstallMsg.text;
    }
  }
}

async function installDirectToGame(fromFiles) {
  await run(
    t("جارٍ بناء الحزمة وفحصها أمنياً وتثبيتها على اللعبة…", "Building, security-validating, and installing directly to game…"),
    t("تعذر التثبيت المباشر", "Direct install failed"),
    async () => {
      if (current === "publish") await savePackSettings();
      const res = await invoke("install_to_game", { fromFiles });
      installStatus = res.status;
      const msg = t(
        `تم تثبيت الترجمة مباشرة (${count(res.installed_files, "file")} · ${res.locale} ${res.release}) مع حفظ النسخ الأصلية ✓`,
        `Installed directly to game (${count(res.installed_files, "file")} · ${res.locale} ${res.release}) with verified backup ✓`,
      );
      lastInstallMsg = { ok: true, text: msg };
      say(msg);
      renderInstallStatus();
    },
  );
  await refreshInstallStatus();
}

async function restoreDirectOriginals() {
  await run(
    t("جارٍ استعادة الملفات الأصلية الموثّقة…", "Restoring verified original game files…"),
    t("تعذرت استعادة الملفات الأصلية", "Restore failed"),
    async () => {
      const res = await invoke("restore_game_originals");
      installStatus = res.status;
      const base = t(
        `تمت استعادة ${count(res.restored, "file")} من النسخ الأصلية ✓`,
        `Restored ${count(res.restored, "file")} original file(s) ✓`,
      );
      const text = res.skipped?.length
        ? `${base} — ${t("تُركت ملفات غيّرها تحديث اللعبة:", "Skipped files changed by game update:")} ${res.skipped.join(", ")}`
        : base;
      lastInstallMsg = { ok: true, text };
      say(text);
      renderInstallStatus();
    },
  );
  await refreshInstallStatus();
}

async function resetInstallRecord() {
  if (!(await ask(
    t("تحقق أولاً من ملفات اللعبة من المتجر (مثل Steam). سيُنقل سجل التثبيت التالف والنسخ المحفوظة جانباً دون حذفها. متابعة؟", "First verify game files in your store (e.g. Steam). The damaged install record and backups will be moved aside, not deleted. Continue?"),
    t("إعادة الضبط", "Reset record"),
  ))) return;
  await run(
    t("جارٍ إعادة ضبط سجل التثبيت…", "Resetting install record…"),
    t("تعذرت إعادة الضبط", "Reset failed"),
    async () => {
      const [aside, st] = await invoke("reset_game_install_record");
      installStatus = st;
      lastInstallMsg = { ok: true, text: `${t("أُعيد ضبط سجل التثبيت. نُقل السجل القديم إلى:", "Install record reset. Old record moved to:")} ${aside}` };
      say(t("أُعيد ضبط سجل التثبيت ✓", "Install record reset ✓"));
      renderInstallStatus();
    },
  );
}

/* ---------- Operations & Polling (Re-entrancy Guarded!) ---------- */

function resetProject() {
  packFrom = askWiki = null;
  reportClosed = false;
  showGamePicker = false;
  pickedChar = "";
  castTab = "cast";
  installStatus = null;
  lastInstallMsg = null;
  lastUploadInfo = null;
  translationMode = null;
  agentPackStatus = null;
  lastAgentExport = null;
  lastAgentImport = null;
  activateRow(null);
  Object.assign(review, { filter: "all", speaker: "", page: 0, pages: 1, rows: [], total: 0 });
  $("lines").replaceChildren();
  for (const id of ["search", "cast-search", "group-search", "group-name", "place-name", "new-character", "wiki-address", "notes", "glossary", "ap-page-out-dir"]) {
    if ($(id)) $(id).value = "";
  }
  $("cast-filter").value = "speaking";
}

async function openGame(path) {
  if (busy || view.status.running || !(await keepFile())) return;
  resetProject();
  current = "projects";
  await run(t("جارٍ فحص ملفات اللعبة…", "Scanning game files…"), t("تعذر فتح اللعبة", "Could not open game"), async () => {
    view = await invoke("open_game", { path });
  });
  render();
  refreshInstallStatus();
  refreshAgentPackStatus();
}

const mayReplace = async (lang) =>
  !(view.status.total && lang !== view.settings.source_lang) ||
  ask(
    t("تغيير لغة الأصل سيستبدل السطور الحالية وترجماتها.", "Changing the source language replaces all current lines and translations."),
    t("استبدال السطور", "Replace lines"),
  );

async function extract() {
  const language = $("source-language").value;
  if (busy || !language || !(await mayReplace(language))) return;
  await run(t("جارٍ استخراج النصوص…", "Extracting text…"), t("تعذر استخراج النصوص", "Extraction failed"), async () => {
    view = await invoke("extract_text", { language });
    review.page = 0;
    say(t(`استُخرج ${count(view.status.total, "line")}.`, `Extracted ${count(view.status.total, "line")}.`));
  });
}

async function importTranslation() {
  if (busy) return;
  const overwrite = view.status.passed + view.status.review > 0 && (await ask(
    t("توجد ترجمات بالفعل. هل يستبدلها الملف المستورد؟", "Existing translations found. Overwrite them with the imported file?"),
    t("استبدال الكل", "Overwrite all"),
    t("ملء الناقص فقط", "Fill missing only"),
  ));
  await run(t("اختر ملف JSON…", "Choose JSON file…"), t("تعذر الاستيراد", "Import failed"), async () => {
    const counts = await invoke("import_translations", { overwrite });
    if (counts) say(t(`تم الاستيراد: ${number(counts[0])} معتمدة، ${number(counts[1])} للمراجعة.`, `Imported: ${number(counts[0])} passed, ${number(counts[1])} review.`));
  });
}

async function autoSetup() {
  const source = $("source-language").value;
  if (!source || busy) return;
  if (!activeTranslatorModel()) {
    go("providers");
    return say(t("اختر نموذج ترجمة أولاً.", "Choose a translation model first."));
  }
  if (!(await mayReplace(source))) return;
  if (view.status.total === 0 || source !== view.settings.source_lang) {
    await run(t("جارٍ استخراج النصوص…", "Extracting text…"), t("تعذر الاستخراج", "Extraction failed"), async () => {
      view = await invoke("extract_text", { language: source });
    });
    if (!view.status.total) return;
  }
  go("cast");
  discover();
}

function discover() {
  if (translationOnly(effectiveDirectorModel())) {
    go("providers");
    return say(t("عيّن نموذج مخرج عاماً (غير Riva) قبل التعرّف على اللعبة.", "Assign a general Director model before discovering the game."));
  }
  askWiki = null;
  castTab = "cast";
  run(t("جارٍ التعرّف على الشخصيات…", "Discovering cast…"), t("تعذر التعرّف على الشخصيات", "Discovery failed"), async () => {
    searching = true;
    view.status = { ...view.status, agents: [], agent_steps: [], agent_thoughts: [], discovery_seconds: 0, discovery_outcome: null };
    renderAgentLive();
    renderTopAndCounters();
    try {
      view = await invoke("discover_game");
    } finally {
      searching = false;
    }
    say(t(
      `الشخصيات: ${number(view.knowledge.characters.length)} · الأماكن: ${number(view.knowledge.places.length)}`,
      `Characters: ${number(view.knowledge.characters.length)} · Places: ${number(view.knowledge.places.length)}`,
    ));
  }).then(() => view.wiki_missing && $("wiki-address").focus());
}

function translateLines(redo) {
  return run(t("جارٍ بدء الترجمة…", "Starting translation…"), t("تعذر بدء الترجمة", "Could not start translation"), async () => {
    reportClosed = false;
    await invoke("start_translation", { review: redo, only: null, speaker: null });
  });
}

async function checkTranslations() {
  let damaged = 0, repairable = 0;
  await run(t("جارٍ فحص الترجمات…", "Checking translations…"), t("تعذر الفحص", "Check failed"), async () => {
    [damaged, repairable] = await invoke("check_translations");
    if (!damaged) say(t("كل الترجمات سليمة ✓", "All translations passed ✓"));
  });
  if (!damaged) return;
  review.speaker = "";
  await setFilter("review", "next");
  if (!repairable) return say(t(`تم نقل ${number(damaged)} سطر به مشاكل إلى «للمراجعة».`, `Moved ${number(damaged)} damaged lines to Review.`));
  if (await ask(t(`وُجدت مشاكل في ${number(damaged)} سطر. هل يُصلحها المصحّح الآن (${number(repairable)})؟`, `Found ${number(damaged)} issues. Repair ${number(repairable)} selected lines with Fixer now?`), t("إصلاح الآن", "Repair now"), t("مراجعة يدوية", "Review manually"))) {
    translateLines(true);
  }
}

async function savePackSettings() {
  const { title, locale, release, target_lang, shape, shape_width, replace_font } = $("pack-form").elements;
  view = await invoke("save_pack_settings", {
    settings: {
      ...view.settings,
      title: title.value.trim() || view.settings.title,
      locale: locale.value.trim(),
      release: release.value.trim(),
      shape_width: Math.max(10, Math.trunc(Number(shape_width.value))) || view.settings.shape_width,
      ...(view.scan && { target_lang: target_lang.value, shape: shape.checked, replace_font: replace_font.checked }),
    },
  });
}

async function exportFile() {
  await run(t("اختر مكان الحفظ…", "Choose save location…"), t("تعذر حفظ الملف", "Export failed"), async () => {
    const saved = await invoke("export_file", { text: $("file-text").value });
    if (!saved) return;
    say(t("حُفظ الملف:", "Saved:"), saved[0]);
  });
}

// Re-entrancy guarded non-overlapping poll loop!
async function pollOnce() {
  if (polling || !view) return;
  polling = true;
  try {
    const before = view.status;
    const status = await invoke("status");
    if (busy) {
      const { log, discovering, discovery_stopping, discovery_seconds, discovery_outcome, agents, agent_steps, agent_thoughts, cloud_batch } = status;
      view.status = { ...view.status, log, discovering, discovery_stopping, discovery_seconds, discovery_outcome, agents, agent_steps, agent_thoughts, cloud_batch };
      view.cloud_batch = cloud_batch;
      renderLogs();
      renderAgentLive();
      renderTopAndCounters();
      renderCloudBatchBar();
      return;
    }
    view.status = status;
    view.cloud_batch = status.cloud_batch;

    if (before.running || review.rows.some((r) => r.locked)) {
      const lockedIndices = review.rows.filter((r) => r.locked).map((r) => r.index);
      if (lockedIndices.length) {
        const fresh = await invoke("rows_at", { indices: lockedIndices });
        for (const data of fresh) {
          const row = review.rows.find((r) => r.index === data.index);
          if (row?.locked) updateRow(Object.assign(row, data));
        }
      }
    }
    if (before.running && !status.running) {
      await refreshView();
      say(view.report?.left ? t("أُوقفت الترجمة.", "Translation stopped.") : t("اكتملت الترجمة ✓", "Translation finished ✓"));
      if (status.failed) showError(t("تعذرت ترجمة بعض السطور", "Some lines failed to translate"), (status.log || []).slice(-20).join("\n"));
    }
    if (status.save_error && !before.save_error) {
      showError(t("تعذر حفظ المشروع", "Could not save project"), status.save_error);
    }
    if (JSON.stringify(before) !== JSON.stringify(status)) {
      renderStatus();
    }
  } catch { /* ignore transient poll errors */ } finally {
    polling = false;
  }
}

function schedulePoll() {
  setTimeout(async () => {
    await pollOnce();
    schedulePoll();
  }, 1000);
}

/* ---------- Popover Smart Positioning ---------- */

function positionPopover(details) {
  if (!details.open) return;
  const sum = details.querySelector("summary");
  const panel = details.querySelector(".pop-panel");
  if (!sum || !panel) return;
  const r = sum.getBoundingClientRect();
  const pw = panel.offsetWidth || 280;
  const ph = panel.offsetHeight || 220;
  const vw = window.innerWidth, vh = window.innerHeight;
  let left = isEnglish() ? r.left : r.right - pw;
  left = Math.max(8, Math.min(vw - pw - 8, left));
  let top = details.classList.contains("up") ? r.top - ph - 6 : r.bottom + 6;
  if (top + ph > vh - 8) top = Math.max(8, r.top - ph - 6);
  if (top < 8) top = Math.min(vh - ph - 8, r.bottom + 6);
  panel.style.left = `${Math.round(left)}px`;
  panel.style.top = `${Math.round(top)}px`;
}

/* ---------- Event Wiring ---------- */

const on = (id, ev, fn) => $(id).addEventListener(ev, fn);

function connect() {
  // Navigation & Theme/Lang
  all("[data-page]").forEach((n) => n.addEventListener("click", () => go(n.dataset.page)));
  all("main form").forEach((f) => f.addEventListener("submit", (e) => e.preventDefault()));
  all("[data-close-modal]").forEach((b) => b.addEventListener("click", () => $(b.dataset.closeModal).close()));

  on("tb-next-cta", "click", () => nextAction?.());
  on("tb-mode-external", "click", () => openExternalAgentMode());
  on("tb-mode-studio", "click", () => openStudioAgentMode());
  on("theme-toggle", "click", () => change("set_tuning", { patch: { theme: view.prefs.theme === "dark" ? "light" : "dark" } }));
  on("lang-toggle", "click", async () => {
    say("");
    $("error").hidden = true;
    await change("set_tuning", { patch: { ui_lang: isEnglish() ? "ar" : "en" } });
    if (current === "translate") loadRows();
  });

  on("sys-warning-close", "click", () => {
    sysWarningDismissed = $("sys-warning-text").textContent;
    $("sys-warning").hidden = true;
  });
  on("error-close", "click", () => ($("error").hidden = true));
  on("error-copy", "click", async () => {
    try {
      await navigator.clipboard.writeText($("error-detail").textContent);
      say(t("نُسخت التفاصيل.", "Details copied."));
    } catch {
      say(t("تعذر النسخ إلى الحافظة.", "Clipboard copy unavailable."));
    }
  });

  // Popover positioning & outside-click dismissal
  all("details.pop").forEach((d) => d.addEventListener("toggle", () => positionPopover(d)));
  document.addEventListener("click", (e) => all("details.pop[open]").forEach((b) => !b.contains(e.target) && (b.open = false)));

  // 1. Projects
  on("btn-switch-game", "click", () => { showGamePicker = !showGamePicker; renderProjects(); });
  on("toggle-single-file", "click", () => { showSingleFile = !showSingleFile; renderProjects(); });
  on("choose-folder", "click", async () => {
    let path;
    await run(t("اختر مجلد اللعبة…", "Choose game folder…"), t("تعذر الاختيار", "Folder pick failed"), async () => (path = await invoke("choose_folder")));
    if (path) openGame(path);
  });
  on("open-last", "click", () => openGame(view.game_dir));
  on("game-search", "input", () => { renderProjects(); sync(); });
  on("source-language", "change", renderLangFiles);
  on("lang-files", "toggle", renderLangFiles);
  on("btn-extract", "click", extract);
  on("btn-auto-setup", "click", autoSetup);
  on("btn-import", "click", importTranslation);
  on("choose-mode-external", "click", () => openExternalAgentMode());
  on("choose-mode-studio", "click", () => openStudioAgentMode({ autoExtract: true }));
  on("review-empty-extract", "click", async () => {
    await extract();
    if (view?.status?.total > 0) loadRows({ page: 0 });
  });
  on("proj-btn-install", "click", () => installDirectToGame(false));
  on("proj-btn-restore", "click", restoreDirectOriginals);
  on("open-file", "click", async () => {
    if (!(await keepFile())) return;
    await run(t("اختر الملف…", "Choose file…"), t("تعذر فتح الملف", "Could not open file"), async () => {
      const text = await invoke("open_file");
      if (text !== null) $("file-text").value = text;
    });
  });
  on("file-text", "input", sync);
  on("analyze-file", "click", async () => {
    if (!(await keepFile())) return;
    await run(t("جارٍ تحليل الملف…", "Analyzing file…"), t("تعذر تحليل الملف", "Could not analyze file"), async () => {
      view = await invoke("analyze_file", { text: $("file-text").value });
      resetProject();
      current = "translate";
    });
  });
  on("export-file", "click", exportFile);

  // 2. Cast
  on("cast-default-accent", "change", (e) => change("set_project_default_accent", { accentId: e.target.value }));
  on("cast-priority", "change", (e) => change("set_dialect_priority", { priority: e.target.value.split(",") }));
  on("discover", "click", discover);
  on("stop-discovery", "click", () => quietly("stop_discovery"));
  on("cast-tabs", "click", (e) => {
    const tab = e.target.closest("[data-tab]");
    if (!tab) return;
    castTab = tab.dataset.tab;
    renderCast();
  });
  on("unclear-banner", "click", () => { $("cast-filter").value = "ask"; renderPeople(); });
  on("cast-search", "input", () => { renderPeople(); sync(); });
  on("cast-filter", "change", () => { renderPeople(); sync(); });
  on("new-character", "input", sync);
  on("add-character", "submit", () => {
    const name = $("new-character").value.trim();
    if (!name) return;
    $("new-character").value = "";
    pickedChar = knownCharacter(name)?.name ?? name;
    $("cast-filter").value = "all";
    $("cast-search").value = "";
    confirmCharacter(pickedChar, {});
  });
  on("group-search", "input", () => { renderAssignments(); sync(); });
  on("group-name", "input", sync);
  on("place-name", "input", sync);
  on("group-form", "submit", () => {
    const g = $("group-name").value.trim().toLowerCase();
    if (!g) return;
    $("group-name").value = "";
    change("set_group_accent", { group: g, accentId: $("group-accent").value || null });
  });
  on("place-form", "submit", () => {
    const p = $("place-name").value.trim().toLowerCase();
    if (!p) return;
    $("place-name").value = "";
    change("set_place_accent", { place: p, accentId: $("place-accent").value || null });
  });
  on("online", "change", (e) => change("set_tuning", { patch: { online_wiki: e.target.checked } }));
  on("notes", "change", saveNotes);
  on("glossary", "change", saveNotes);
  on("wiki-address", "input", sync);
  on("wiki-ask", "submit", async () => {
    await saveNotes();
    if (!view.prefs.online_wiki) await change("set_tuning", { patch: { online_wiki: true } });
    discover();
  });
  on("wiki-skip", "click", () => { askWiki = false; renderCast(); });
  on("other-wiki", "click", () => { askWiki = true; renderCast(); $("wiki-address").focus(); });
  on("open-wiki", "click", () => quietly("open_wiki"));

  // 3. Translate Workspace
  on("translate", "click", () => translateLines(false));
  on("redo", "click", () => translateLines(true));
  on("check", "click", checkTranslations);
  on("pause", "click", () => quietly("pause_translation", { paused: !view.status.paused }));
  on("stop", "click", () => quietly("stop_translation"));
  on("answer", "click", () => { review.speaker = ""; setFilter("review", "next"); });
  on("report-close", "click", () => { reportClosed = true; renderStatus(); });
  on("export-lines", "click", exportFile);

  let searchTimer;
  on("search", "input", () => { clearTimeout(searchTimer); searchTimer = setTimeout(() => loadRows({ page: 0 }), 200); });
  on("by-character", "change", (e) => { review.speaker = e.target.value; loadRows({ page: 0 }); });
  on("page-back", "click", () => loadRows({ page: review.page - 1 }));
  on("page-next", "click", () => loadRows({ page: review.page + 1 }));
  on("page-number", "change", (e) => loadRows({ page: Math.max(0, Math.trunc(Number(e.target.value)) - 1 || 0) }));
  on("select-all", "click", () => run("", t("تعذر التحديد", "Select failed"), () => invoke("select_rows", { ...rowQuery(), selected: true })));
  on("select-none", "click", () => run("", t("تعذر إلغاء التحديد", "Deselect failed"), () => invoke("select_rows", { ...rowQuery(), selected: false })));

  // Inspector controls
  on("btn-toggle-inspector", "click", () => {
    const insp = $("tr-inspector");
    if (window.innerWidth <= 1020) insp.classList.toggle("force-open");
    else insp.classList.toggle("collapsed");
  });
  on("line-character", "change", async (e) => {
    if (!review.active) return;
    await commitRowEdit(review.active, { character: e.target.value });
    await refreshView();
  });
  on("line-accent", "change", (e) => review.active && commitRowEdit(review.active, { accent_override: e.target.value }));
  on("insp-retranslate", "click", () => {
    if (!review.active || busy || view.status.running) return;
    if (!activeTranslatorModel()) return go("providers");
    const idx = review.active.index;
    run("", t("تعذرت إعادة الترجمة", "Retranslate failed"), async () => {
      reportClosed = false;
      await invoke("start_translation", { review: true, only: idx, speaker: null });
    });
  });
  on("insp-open-char", "click", () => {
    if (!review.active?.entry?.character) return;
    pickedChar = review.active.entry.character;
    castTab = "cast";
    go("cast");
  });

  // Single Tuning Popover -> set_tuning
  const saveTuning = (patch) => change("set_tuning", { patch: { provider_id: translatorTarget().provider_id, ...patch } });
  on("tune-workers", "change", (e) => saveTuning({ workers: clamp(e.target.value, 1, 32) }));
  on("tune-batch-lines", "change", (e) => saveTuning({ batch_lines: clamp(e.target.value, 1, 200) }));
  on("tune-batch-words", "change", (e) => saveTuning({ batch_words: Math.min(8000, Math.max(0, Math.trunc(Number(e.target.value)) || 0)) }));
  on("tune-rpm", "change", (e) => saveTuning({ rate_limit_rpm: Math.min(10000, Math.max(0, Math.trunc(Number(e.target.value)) || 0)) }));
  on("tune-timeout", "change", (e) => saveTuning({ timeout_secs: clamp(e.target.value, 10, 1800) }));
  on("tuning-reset", "click", () => saveTuning({ workers: activeTranslatorProvider()?.default_workers || 4, batch_lines: 60, batch_words: 0, rate_limit_rpm: 0, timeout_secs: 120 }));
  on("btn-open-log-drawer", "click", () => { $("tuning-pop").open = false; renderRunDrawer(); $("modal-run-log").showModal(); });
  on("btn-run-details", "click", () => { renderRunDrawer(); $("modal-run-log").showModal(); });

  // External Agent Pack Workspace (Dedicated 2-Step Page)
  on("btn-agent-pack", "click", () => openExternalAgentMode());
  on("ap-back-mode", "click", () => {
    go("projects");
    $("mode-chooser-card")?.scrollIntoView({ behavior: "smooth", block: "nearest" });
  });
  on("ap-switch-to-studio", "click", () => openStudioAgentMode());
  on("ap-source-lang", "change", (e) => {
    if ($("source-language")) $("source-language").value = e.target.value;
    renderLangFiles();
  });
  on("ap-extract-only", "click", async () => {
    if ($("source-language") && $("ap-source-lang")?.value) {
      $("source-language").value = $("ap-source-lang").value;
    }
    await extract();
    await refreshAgentPackStatus();
  });
  on("ap-page-pick-out", "click", async () => {
    try {
      const dir = await invoke("pick_folder", { title: t("اختر مجلد التصدير", "Choose export folder") });
      if (dir) {
        $("ap-page-out-dir").value = dir;
        renderAgentPack();
        refreshAgentPackStatus(dir);
      }
    } catch (e) { showError(t("تعذر الاختيار", "Pick failed"), String(e)); }
  });
  on("ap-page-out-dir", "change", () => {
    renderAgentPack();
    refreshAgentPackStatus();
  });
  on("ap-page-reset-out", "click", () => {
    $("ap-page-out-dir").value = "";
    renderAgentPack();
    refreshAgentPackStatus(null);
  });
  on("ap-page-export-btn", "click", exportAgentPackFromPage);
  on("ap-exp-open-folder", "click", () => {
    const dir = lastAgentExport?.out_dir || agentPackStatus?.pack_dir || agentPackStatus?.default_dir;
    openPackFolder(dir);
  });
  on("ap-exp-copy-path", "click", () => {
    const dir = lastAgentExport?.out_dir || agentPackStatus?.pack_dir || agentPackStatus?.default_dir;
    copyText(dir, "نُسخ مسار مجلد الحزمة ✓", "Pack folder path copied ✓");
  });
  on("ap-copy-prompt-btn", "click", () => {
    const prompt = lastAgentExport?.agent_prompt || agentPackStatus?.agent_prompt || "";
    copyText(prompt, "نُسخ الأمر الجاهز للوكيل الخارجي ✓", "External agent prompt copied ✓");
  });
  on("ap-existing-open", "click", () => openPackFolder(agentPackStatus?.pack_dir || agentPackStatus?.default_dir));
  on("ap-existing-copy-prompt", "click", () => copyText(agentPackStatus?.agent_prompt || "", "نُسخ الأمر الجاهز للوكيل ✓", "Agent prompt copied ✓"));
  on("ap-existing-import", "click", () => importAgentPackByPath(agentPackStatus?.pack_dir || agentPackStatus?.default_dir));
  on("ap-page-import-last", "click", () => {
    const dir = lastAgentExport?.out_dir || agentPackStatus?.pack_dir || agentPackStatus?.default_dir;
    importAgentPackByPath(dir);
  });
  on("ap-page-import-folder", "click", async () => {
    try {
      const dir = await invoke("pick_folder", { title: t("اختر مجلد الحزمة المترجمة", "Choose translated Agent Pack folder") });
      if (dir) importAgentPackByPath(dir);
    } catch (e) { showError(t("تعذر الاختيار", "Pick failed"), String(e)); }
  });
  on("ap-page-import-file", "click", async () => {
    try {
      const file = await invoke("pick_file", { title: t("اختر ملف TSV المترجم", "Choose translated TSV file"), extensions: ["tsv"] });
      if (file) importAgentPackByPath(file);
    } catch (e) { showError(t("تعذر الاختيار", "Pick failed"), String(e)); }
  });
  on("ap-go-review", "click", () => {
    review.speaker = "";
    $("search").value = "";
    current = "translate";
    render();
    setFilter("review", "next");
  });
  on("ap-go-editor", "click", () => go("translate"));
  on("ap-go-cast", "click", () => go("cast"));
  on("ap-go-publish", "click", () => go("publish"));

  // Option C: Cloud Batch Modal & Strip
  on("btn-cloud-batch", "click", () => {
    const waiting = view.status.waiting || 0;
    const per = clamp($("cb-batch-lines").value, 20, 200);
    $("cb-modal-info").textContent = t(
      `السطور المنتظرة: ${number(waiting)} (نحو ${number(Math.ceil(waiting / per))} دفعة داخلية عبر ${activeTranslatorProvider()?.name || "—"}).`,
      `Waiting lines: ${number(waiting)} (~${number(Math.ceil(waiting / per))} internal batches via ${activeTranslatorProvider()?.name || "—"}).`,
    );
    const cb = view.cloud_batch || view.status?.cloud_batch;
    $("cb-modal-active").hidden = !cb;
    if (cb) {
      $("cb-modal-active").replaceChildren(
        h("strong", { textContent: `${t("دفعة نشطة:", "Active batch:")} ${cb.state}` }),
        ltr(cb.batch_id, "mono-num"),
        h("p", {}, fracNode(cb.completed, cb.total), ` · ${count(cb.total_lines, "line")}`),
      );
    }
    $("modal-cloud-batch").showModal();
  });
  on("cb-submit-btn", "click", async () => {
    const batchLines = clamp($("cb-batch-lines").value, 20, 200);
    $("modal-cloud-batch").close();
    await run(t("جارٍ إرسال الدفعة السحابية…", "Submitting Cloud Batch…"), t("تعذر إرسال الدفعة السحابية", "Cloud Batch submit failed"), async () => {
      const cb = await invoke("submit_cloud_batch", { batchLines });
      view.cloud_batch = cb;
      say(t("تم إرسال الدفعة السحابية:", "Cloud Batch submitted:"), cb.batch_id);
    });
  });
  on("cb-poll", "click", () => run(t("جارٍ تحديث حالة الدفعة…", "Polling Cloud Batch…"), t("تعذر تحديث الدفعة", "Poll failed"), async () => {
    view.cloud_batch = await invoke("poll_cloud_batch");
    say(t(`حالة الدفعة: ${view.cloud_batch.state}`, `Batch state: ${view.cloud_batch.state}`));
  }));
  on("cb-collect", "click", () => run(t("جارٍ جمع نتائج الدفعة وفحصها…", "Collecting Cloud Batch results…"), t("تعذر جمع النتائج", "Collect failed"), async () => {
    const res = await invoke("collect_cloud_batch");
    say(t(`جُمعت ${number(res.imported)} ترجمة (${number(res.passed)} معتمدة، ${number(res.needs_review)} للمراجعة).`, `Collected ${number(res.imported)} lines (${number(res.passed)} passed, ${number(res.needs_review)} review).`));
  }));
  on("cb-cancel", "click", async () => {
    if (!(await ask(t("إلغاء الدفعة السحابية الجارية؟", "Cancel active Cloud Batch job?"), t("إلغاء الدفعة", "Cancel batch")))) return;
    run("", t("تعذر الإلغاء", "Cancel failed"), async () => { view.cloud_batch = await invoke("cancel_cloud_batch"); });
  });
  on("cb-clear", "click", () => run("", t("تعذر المسح", "Clear failed"), async () => { await invoke("clear_cloud_batch"); view.cloud_batch = null; }));

  // 4. Global Dialect Library CRUD
  on("dialect-search", "input", renderDialectLibrary);
  on("reload-accents", "click", async () => {
    try {
      const payload = await invoke("reload_accents");
      await applyAccentsPayload(payload, t("أُعيد تحميل مكتبة اللهجات.", "Dialect library reloaded."));
    } catch (e) { showError(t("تعذرت إعادة التحميل", "Reload failed"), String(e)); }
  });
  on("de-tabs", "click", (e) => {
    const tab = e.target.closest("[data-dtab]");
    if (!tab) return;
    dialectTab = tab.dataset.dtab;
    renderDialectEditor();
  });
  on("de-field-name", "input", (e) => { if (dialectDraft) { dialectDraft.name = e.target.value; dialectDirty = true; } });
  on("de-field-summary", "input", (e) => { if (dialectDraft) { dialectDraft.summary = e.target.value; dialectDirty = true; } });
  on("de-field-guidance", "input", (e) => { if (dialectDraft) { dialectDraft.system_guidance = e.target.value; dialectDirty = true; } });

  const addChipToDraft = (key) => {
    const inp = $(`add-${key}`);
    const val = inp.value.trim();
    if (!val || !dialectDraft) return;
    dialectDraft[key] = dialectDraft[key] || [];
    if (!dialectDraft[key].includes(val)) dialectDraft[key].push(val);
    inp.value = "";
    dialectDirty = true;
    renderDialectEditor();
  };
  all("[data-chip-add]").forEach((b) => {
    const key = b.dataset.chipAdd;
    b.addEventListener("click", () => addChipToDraft(key));
    $(`add-${key}`).addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); addChipToDraft(key); } });
  });
  on("de-add-lex", "click", () => {
    if (!dialectDraft) return;
    dialectDraft.lexicon = dialectDraft.lexicon || [];
    dialectDraft.lexicon.push({ en: "", msa: "", to: "" });
    dialectDirty = true;
    renderDialectEditor();
  });
  on("de-add-ex", "click", () => {
    if (!dialectDraft) return;
    dialectDraft.examples = dialectDraft.examples || [];
    dialectDraft.examples.push({ source: "", target: "", note: null });
    dialectDirty = true;
    renderDialectEditor();
  });
  on("de-save", "click", async () => {
    if (!dialectDraft) return;
    try {
      const issues = await invoke("validate_accent", { accent: dialectDraft });
      if (issues.length) {
        $("de-validation-box").hidden = false;
        $("de-validation-box").textContent = issues.join(" · ");
        return showError(t("توجد أخطاء في اللهجة", "Dialect validation failed"), issues.join("\n"));
      }
      const payload = await invoke("save_accent", { accent: dialectDraft });
      await applyAccentsPayload(payload, t("حُفظت اللهجة ✓", "Dialect saved ✓"));
    } catch (e) { showError(t("تعذر حفظ اللهجة", "Save dialect failed"), String(e)); }
  });
  on("de-make-default", "click", () => selectedDialectId && change("set_project_default_accent", { accentId: selectedDialectId }));
  on("de-reset", "click", async () => {
    if (!selectedDialectId || !(await ask(t("استعادة النسخة الأصلية المدمجة لهذه اللهجة؟", "Reset this dialect back to the bundled original?"), t("استعادة", "Reset")))) return;
    try {
      const payload = await invoke("reset_accent", { id: selectedDialectId });
      await applyAccentsPayload(payload, t("استُعيدت اللهجة الأصلية.", "Dialect reset to original."));
    } catch (e) { showError(t("تعذرت الاستعادة", "Reset failed"), String(e)); }
  });
  on("de-delete", "click", async () => {
    if (!selectedDialectId || !(await ask(t("حذف هذه اللهجة المخصّصة نهائياً؟", "Permanently delete this custom dialect?"), t("حذف", "Delete")))) return;
    try {
      const payload = await invoke("delete_accent", { id: selectedDialectId });
      await applyAccentsPayload(payload, t("حُذفت اللهجة.", "Dialect deleted."));
    } catch (e) { showError(t("تعذر الحذف", "Delete failed"), String(e)); }
  });
  on("btn-new-dialect", "click", () => {
    dialectModalMode = "create";
    $("md-title").textContent = t("إنشاء لهجة جديدة", "Create New Dialect");
    $("md-submit").textContent = t("إنشاء", "Create");
    $("md-id").value = "";
    $("md-name").value = "";
    $("modal-dialect").showModal();
  });
  on("de-duplicate", "click", () => {
    if (!dialectDraft) return;
    dialectModalMode = "duplicate";
    $("md-title").textContent = t("نسخ اللهجة", "Duplicate Dialect");
    $("md-submit").textContent = t("نسخ", "Duplicate");
    $("md-id").value = `${dialectDraft.id}_copy`;
    $("md-name").value = `${dialectDraft.name} (${t("نسخة", "Copy")})`;
    $("modal-dialect").showModal();
  });
  on("md-form", "submit", async (e) => {
    e.preventDefault();
    const newId = $("md-id").value.trim().toLowerCase();
    const newName = $("md-name").value.trim();
    if (!newId || !newName) return;
    try {
      let payload;
      if (dialectModalMode === "duplicate") {
        payload = await invoke("duplicate_accent", { sourceId: selectedDialectId, newId, newName });
      } else {
        payload = await invoke("create_accent", {
          accent: {
            schema_version: 1, id: newId, name: newName, locale: "ar",
            summary: newName, system_guidance: t("اكتب بهذه اللهجة بشكل طبيعي وواضح.", "Write naturally in this dialect."),
            preferred_phrases: [], avoid_phrases: [], examples: [], grammar: [], lexicon: [], markers: [], forbidden: [],
          },
        });
      }
      $("modal-dialect").close();
      selectedDialectId = newId;
      await applyAccentsPayload(payload, t("أُضيفت اللهجة إلى المكتبة ✓", "Dialect added ✓"));
    } catch (err) { showError(t("تعذر إنشاء اللهجة", "Dialect creation failed"), String(err)); }
  });

  // 5. Providers & Model Roles
  const pushRoles = () => {
    const fxProv = $("role-fx-prov").value;
    const drProv = $("role-dr-prov").value;
    const trProv = $("role-tr-prov").value;
    const trModel = $("role-tr-model").value.trim();
    const fxModel = $("role-fx-model").value.trim();
    const drModel = $("role-dr-model").value.trim();
    saveModelRoles({
      translator: { provider_id: trProv, model: trModel },
      fixer: fxProv && fxProv !== "__off__" && fxModel ? { provider_id: fxProv, model: fxModel } : null,
      director: drProv && drProv !== "__off__" && drModel ? { provider_id: drProv, model: drModel } : null,
    });
  };
  for (const id of ["role-tr-prov", "role-tr-model", "role-fx-prov", "role-fx-model", "role-dr-prov", "role-dr-model"]) {
    on(id, "change", pushRoles);
  }

  on("btn-add-provider", "click", () => {
    $("mp-name").value = "";
    $("mp-url").value = "";
    $("modal-provider").showModal();
  });
  on("mp-form", "submit", async (e) => {
    e.preventDefault();
    const name = $("mp-name").value.trim();
    const kind = $("mp-kind").value;
    const baseUrl = $("mp-url").value.trim();
    if (!name || !baseUrl) return;
    if (await change("add_provider", { name, kind, baseUrl })) {
      $("modal-provider").close();
      selectedProviderId = view.prefs.providers.at(-1)?.id || selectedProviderId;
      renderProviders();
      say(t("أُضيف المزوّد ✓", "Provider added ✓"));
    }
  });
  on("pv-save", "click", async () => {
    const pv = providerById(selectedProviderId);
    if (!pv) return;
    const updated = {
      ...pv,
      name: $("pv-name").value.trim() || pv.name,
      kind: $("pv-kind").value,
      base_url: $("pv-url").value.trim(),
      rate_limit_rpm: Math.min(10000, Math.max(0, Math.trunc(Number($("pv-rpm").value)) || 0)),
      timeout_secs: clamp($("pv-timeout").value, 10, 1800),
      default_workers: clamp($("pv-workers").value, 1, 32),
      max_tokens: clamp($("pv-max-tokens").value, 512, 65536),
    };
    if (await change("save_provider", { provider: updated })) say(t("حُفظ المزوّد ✓", "Provider saved ✓"));
  });
  on("pv-delete", "click", async () => {
    if (!selectedProviderId || !(await ask(t("حذف هذا المزوّد ومفاتيحه؟", "Delete this provider and its keys?"), t("حذف", "Delete")))) return;
    change("delete_provider", { providerId: selectedProviderId });
  });
  on("pv-key-secret", "input", sync);
  on("pv-key-reveal", "click", () => {
    const inp = $("pv-key-secret");
    inp.type = inp.type === "password" ? "text" : "password";
  });
  on("pv-add-key-form", "submit", async (e) => {
    e.preventDefault();
    const secret = $("pv-key-secret").value.trim();
    if (!secret || !selectedProviderId) return;
    const label = $("pv-key-label").value.trim() || `Key ${(providerById(selectedProviderId)?.keys?.length || 0) + 1}`;
    if (await change("add_provider_key", { providerId: selectedProviderId, label, secret })) {
      $("pv-key-label").value = "";
      $("pv-key-secret").value = "";
      $("pv-key-secret").type = "password";
      say(t("أُضيف المفتاح بنجاح ✓", "API key added ✓"));
    }
  });
  on("pv-fetch", "click", () => run(t("جارٍ جلب النماذج…", "Fetching models…"), t("تعذر جلب النماذج", "Fetch models failed"), async () => {
    const list = await invoke("fetch_provider_models", { providerId: selectedProviderId });
    say(t(`تم العثور على ${number(list.length)} نموذج.`, `Found ${number(list.length)} models.`));
  }));
  on("pv-test", "click", async () => {
    const pv = providerById(selectedProviderId);
    if (!pv) return;
    const resBox = $("pv-test-result");
    resBox.className = "notice";
    resBox.textContent = t("جارٍ اختبار الاتصال…", "Testing connection…");
    resBox.hidden = false;
    try {
      const model = translatorTarget().provider_id === pv.id ? activeTranslatorModel() || null : (pv.cached_models?.[0] || null);
      const r = await invoke("test_provider_connection", { providerId: pv.id, model });
      resBox.className = `notice ${r.ok ? "ok" : "danger"}`;
      resBox.replaceChildren(
        h("strong", { textContent: r.ok ? "✓ " : "✕ " }),
        h("bdi", { dir: "auto", textContent: r.message }),
        " · ",
        ltr(`${number(r.latency_ms)}ms`, "mono-num"),
        ...(r.model_count != null ? [" · ", h("span", { textContent: `${number(r.model_count)} ${t("نموذج", "models")}` })] : []),
      );
    } catch (e) {
      resBox.className = "notice danger";
      resBox.textContent = String(e);
    }
  });
  on("pv-model-filter", "input", renderProviders);

  // 6. Publish
  $("pack-form").addEventListener("change", async (e) => {
    if (e.target.name === "source") packFrom = e.target.value;
    else if (e.target.name) await savePackSettings().catch((err) => showError(t("تعذر حفظ البيانات", "Save failed"), String(err)));
    else return;
    render();
  });
  on("choose-files", "click", () => run("", t("تعذر الاختيار", "Pick failed"), () => invoke("choose_pack_files")));
  on("choose-originals", "click", () => run("", t("تعذر الاختيار", "Pick failed"), () => invoke("choose_originals")));
  on("save-pack", "click", () => run(t("جارٍ بناء الحزمة…", "Building pack…"), t("تعذر حفظ الحزمة", "Build pack failed"), async () => {
    await savePackSettings();
    const path = await invoke("save_pack", { fromFiles: $("pack-form").elements.source.value === "files" });
    if (path) say(t("حُفظت الحزمة ✓", "Pack saved ✓"), path);
  }));
  on("install-direct-pack", "click", () => installDirectToGame($("pack-form").elements.source.value === "files"));
  on("restore-direct-pack", "click", restoreDirectOriginals);
  on("reset-install-record", "click", resetInstallRecord);
  on("upload-pack", "click", () => {
    const inputToken = $("catalog-token").value.trim();
    if (!view.catalog_token_saved && !inputToken) {
      const adv = $("catalog-advanced");
      adv.open = true;
      $("upload-blocked").textContent = t(
        "أدخل رمز النشر في إعدادات الخادم المتقدمة ثم اضغط «رفع إلى المنصة».",
        "Enter your publish token in Advanced server settings, then click Publish to Platform.",
      );
      $("upload-blocked").hidden = false;
      $("catalog-token").focus();
      $("catalog-token").scrollIntoView({ behavior: "smooth", block: "nearest" });
      return;
    }
    $("upload-blocked").hidden = true;
    run(t("جارٍ رفع الحزمة إلى المنصة…", "Publishing pack to platform…"), t("تعذر رفع الحزمة", "Upload failed"), async () => {
      await savePackSettings();
      const pack = await invoke("upload_pack", {
        fromFiles: $("pack-form").elements.source.value === "files",
        token: $("catalog-token").value,
      });
      $("catalog-token").value = "";
      const liveUrl = `${effectiveCatalogUrl()}/library/${encodeURIComponent(pack.pack_id)}`;
      lastUploadInfo = { pack, liveUrl };
      renderUploadResult();
      say(
        t(
          `رُفعت النسخة v${pack.latest_version} من ${iso(pack.title)} على المنصة ✓`,
          `Published v${pack.latest_version} of ${pack.title} to platform ✓`,
        ),
        liveUrl,
      );
    });
  });
  on("catalog-url", "change", (e) => change("set_tuning", { patch: { catalog_url: e.target.value.trim() } }));
  on("catalog-token", "input", sync);

  // Global Keyboard Shortcuts (Alt+1..7, Ctrl+F, Ctrl+Enter, Ctrl+Up/Down, F6, Escape)
  const PAGES = ["projects", "cast", "translate", "agent-pack", "dialects", "providers", "publish"];
  document.addEventListener("keydown", (e) => {
    if ($("ask").open) return;
    if (e.altKey && !e.ctrlKey && /^Digit[1-7]$/.test(e.code)) {
      go(PAGES[Number(e.code.slice(5)) - 1]);
      return e.preventDefault();
    }
    if (e.key === "Escape" && document.querySelector("details.pop[open]")) {
      all("details.pop[open]").forEach((b) => (b.open = false));
      return e.preventDefault();
    }
    if (e.ctrlKey && e.code === "KeyF") {
      if (current === "cast") { $("cast-search").focus(); return e.preventDefault(); }
      if (current === "dialects") { $("dialect-search").focus(); return e.preventDefault(); }
      if (current === "translate" && view.status.total) { $("search").focus(); return e.preventDefault(); }
    }
    if (current !== "translate" || !view.status.total) return;
    if (e.key === "F6" && review.active) {
      ($("lines").contains(document.activeElement) ? $("line-character") : review.active.node.querySelector("textarea")).focus();
      e.preventDefault();
    } else if (e.ctrlKey && e.key === "Enter" && review.active) {
      acceptRow(review.active);
      e.preventDefault();
    } else if (e.ctrlKey && e.key === "ArrowDown") {
      stepRow(1);
      e.preventDefault();
    } else if (e.ctrlKey && e.key === "ArrowUp") {
      stepRow(-1);
      e.preventDefault();
    }
  });
}

async function start() {
  view = await invoke("state");
  $("file-text").value = await invoke("file_text");
  if (view.status.running) current = "translate";
  else if (view.file_mode) { current = "projects"; showSingleFile = true; }
  connect();
  render();
  if (view.title && !view.file_mode) refreshInstallStatus();
  if (view.title || view.file_mode) refreshAgentPackStatus();
  if (current === "translate" && view.status.total) loadRows();
  schedulePoll();
  try {
    games = await invoke("list_games");
  } catch (error) {
    games = [];
    showError(t("تعذر البحث عن الألعاب", "Scanning games failed"), String(error));
  }
  renderProjects();
  sync();
}

start();
