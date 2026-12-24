(() => {
  "use strict";

  const STEP_LABELS = {
    1: "الخطوة 1: اللغة والاستخراج",
    2: "الخطوة 2: التصدير والترجمة",
    3: "الخطوة 3: الخط والمعاينة",
    4: "الخطوة 4: التطبيق والحماية",
  };

  const state = {
    engines: [],
    enginesById: {},
    fonts: [],
    selectedFontId: "",
    providerTemplates: [],
    providers: [],
    stylePresets: [],
    settings: {},
    editingProviderId: "",
    activeProviderId: "",
    selectedTemplateId: "lmstudio",
    discoveredModels: [],
    aiPollTimer: null,
    agentPollTimer: null,
    agentDrafts: {},
    agentQuestionsSig: "",
    agentCharsSig: "",
    currentProject: null,
    categories: [],
    selectedCategories: [],
    selectedTargetLang: "",
    currentStep: 1,
    currentSheet: null,
    sheetOffset: 0,
    sheetLimit: 60,
    searchTimer: null,
  };

  const $ = (id) => document.getElementById(id);

  function showToast(msg, isError = false) {
    const el = $("toast");
    el.textContent = msg;
    el.classList.toggle("error", isError);
    el.classList.remove("hidden");
    clearTimeout(el._timer);
    el._timer = setTimeout(() => el.classList.add("hidden"), 4200);
  }

  function escapeHtml(str) {
    return String(str ?? "")
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }

  function formatBytes(bytes) {
    if (!bytes) return "—";
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
  }

  async function apiJson(url, opts = {}) {
    const res = await fetch(url, {
      headers: { "Content-Type": "application/json", ...(opts.headers || {}) },
      ...opts,
    });
    const data = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(data.error || `خطأ (${res.status})`);
    return data;
  }

  function switchTab(tabName) {
    const viewLabels = { games: "المشاريع", wizard: "ورشة الترجمة", engines: "المحركات", settings: "الإعدادات" };
    document.querySelectorAll(".nav-btn").forEach((b) => {
      b.classList.toggle("active", b.dataset.tab === tabName);
      b.setAttribute("aria-current", b.dataset.tab === tabName ? "page" : "false");
    });
    document.querySelectorAll(".tab-panel").forEach((p) => {
      p.classList.toggle("active", p.id === `tab-${tabName}`);
    });
    const view = $("topbar-current-view");
    if (view) view.textContent = viewLabels[tabName] || "مساحة العمل";
  }

  function goToStep(stepNum) {
    state.currentStep = Math.max(1, Math.min(4, Number(stepNum)));
    document.querySelectorAll(".step-tab").forEach((t) => {
      const n = Number(t.dataset.step);
      t.classList.toggle("active", n === state.currentStep);
      t.classList.toggle("done", n < state.currentStep);
    });
    document.querySelectorAll(".wizard-step").forEach((el) => {
      el.classList.toggle("active", el.id === `step-${state.currentStep}`);
    });
    $("mini-project-step").textContent = STEP_LABELS[state.currentStep] || "";

    if (state.currentStep === 3) {
      renderFontsUI();
      previewFont();
    } else if (state.currentStep === 4) {
      updateApplySummary();
    }
  }

  // ---- Engines ----
  async function loadEngines() {
    const data = await apiJson("/api/engines");
    state.engines = data.engines || [];
    state.enginesById = {};
    state.engines.forEach((e) => (state.enginesById[e.id] = e));

    $("engines-grid").innerHTML = state.engines
      .map((e) => {
        const pct = Math.round((e.ease_score / 5) * 100);
        const tips = (e.tips_ar || []).map((t) => `<li>${escapeHtml(t)}</li>`).join("");
        const fmts = (e.formats || []).map((f) => `<span class="badge" dir="ltr">${escapeHtml(f)}</span>`).join("");
        return `
          <article class="engine-card">
            <div class="engine-head">
              <div>
                <div class="engine-name">${escapeHtml(e.name_ar)}</div>
                <div class="engine-en" dir="ltr">${escapeHtml(e.name_en)}</div>
              </div>
              <span class="badge tier-${escapeHtml(e.ease_tier)}">${escapeHtml(e.ease_label_ar)} · ${e.ease_score}/5</span>
            </div>
            <div class="ease-bar"><div class="ease-bar-fill fill-${escapeHtml(e.ease_tier)}" style="width:${pct}%"></div></div>
            <div class="badge-row">${fmts}</div>
            <p class="muted small">${escapeHtml(e.summary_ar)}</p>
            <ul class="engine-tips">${tips}</ul>
          </article>
        `;
      })
      .join("");
  }

  // ---- Games & Projects ----
  async function loadProjects() {
    const data = await apiJson("/api/projects");
    const projects = data.projects || [];
    $("projects-count").textContent = `${projects.length}`;
    $("saved-projects-block").classList.toggle("hidden", projects.length === 0);

    const grid = $("projects-grid");
    grid.innerHTML = projects
      .map((p) => {
        const info = p.engine_info || state.enginesById[p.scan?.engine_id] || {};
        const sheets = p.sheet_summary || [];
        const total = sheets.reduce((a, s) => a + (s.count || 0), 0);
        const tr = sheets.reduce((a, s) => a + (s.translated || 0), 0);
        return `
          <div class="game-card">
            <div class="game-card-title" dir="ltr">${escapeHtml(p.game_name)}</div>
            <div class="badge-row">
              <span class="badge">${escapeHtml(info.name_ar || p.scan?.engine_id)}</span>
              <span class="badge tier-${escapeHtml(info.ease_tier || "medium")}">${escapeHtml(info.ease_label_ar || "")} · ${info.ease_score || ""}/5</span>
            </div>
            <div class="muted small">${sheets.length ? `${sheets.length} ورقة · ${tr}/${total} مترجم` : "جاهزة لاستخراج النصوص"}</div>
            <div><button class="btn btn-primary btn-sm" data-open-project="${escapeHtml(p.id)}">متابعة</button></div>
          </div>
        `;
      })
      .join("");

    grid.querySelectorAll("[data-open-project]").forEach((btn) => {
      btn.addEventListener("click", async () => {
        try {
          const d = await apiJson(`/api/projects/${encodeURIComponent(btn.dataset.openProject)}`);
          openProject(d.project);
        } catch (err) {
          showToast(err.message, true);
        }
      });
    });
  }

  async function discoverGames() {
    const btn = $("btn-discover");
    btn.disabled = true;
    $("discovered-count").textContent = "جاري الفحص...";
    try {
      const data = await apiJson("/api/discover");
      const games = data.games || [];
      $("discovered-count").textContent = `${games.length}`;
      const grid = $("discovered-grid");
      if (!games.length) {
        grid.innerHTML = `<div class="empty-state">لم يُعثر على ألعاب تلقائياً. يمكنك اختيار المجلد من الأعلى.</div>`;
        return;
      }
      grid.innerHTML = games
        .map(
          (g) => `
          <div class="game-card">
            <div class="game-card-title" dir="ltr">${escapeHtml(g.name)}</div>
            <div class="badge-row">
              <span class="badge">${escapeHtml(g.store)}</span>
              <span class="badge" dir="ltr">${escapeHtml(g.engine_detail || g.engine_name_ar)}</span>
              <span class="badge tier-${escapeHtml(g.ease_tier)}">${escapeHtml(g.ease_label_ar)} · ${g.ease_score}/5</span>
              ${g.profile_name ? `<span class="badge badge-info">Profile جاهز</span>` : ""}
            </div>
            <div class="game-card-path" dir="ltr">${escapeHtml(g.path)}</div>
            <div>
              <button class="btn btn-primary btn-sm" data-scan-path="${escapeHtml(g.path)}" data-scan-name="${escapeHtml(g.name)}" data-scan-store="${escapeHtml(g.store)}">بدء التعريب</button>
            </div>
          </div>
        `
        )
        .join("");

      grid.querySelectorAll("[data-scan-path]").forEach((b) => {
        b.addEventListener("click", () => scanAndOpen(b.dataset.scanPath, b.dataset.scanName, b.dataset.scanStore));
      });
    } catch (err) {
      $("discovered-count").textContent = "خطأ";
      showToast(err.message, true);
    } finally {
      btn.disabled = false;
    }
  }

  async function scanAndOpen(path, name = "", store = "Manual") {
    try {
      showToast("جاري فحص ملفات اللعبة...");
      const data = await apiJson("/api/scan", {
        method: "POST",
        body: JSON.stringify({ path, name, store }),
      });
      await loadProjects();
      openProject(data.project);
    } catch (err) {
      showToast(err.message, true);
    }
  }

  // ---- Wizard ----
  function openProject(project) {
    state.currentProject = project;
    state.currentSheet = null;
    state.sheetOffset = 0;

    const scan = project.scan || {};
    const info = project.engine_info || state.enginesById[scan.engine_id] || {};

    $("mini-project-name").textContent = project.game_name;
    $("wizard-empty").classList.add("hidden");
    $("wizard-shell").classList.remove("hidden");

    $("ws-game-name").textContent = project.game_name;
    $("ws-store").textContent = scan.store || "Manual";
    $("ws-engine").textContent = scan.engine_detail || info.name_ar || scan.engine_id;
    $("ws-ease").textContent = `${info.ease_label_ar || ""} · ${info.ease_score || ""}/5`;
    $("ws-ease").className = `badge tier-${info.ease_tier || "medium"}`;

    const profBadge = $("ws-profile");
    if (scan.profile_name) {
      profBadge.textContent = scan.profile_name;
      profBadge.classList.remove("hidden");
    } else {
      profBadge.classList.add("hidden");
    }

    const notesStrip = $("ws-notes-strip");
    if ((scan.notes_ar || []).length) {
      notesStrip.textContent = scan.notes_ar[0];
      notesStrip.classList.remove("hidden");
    } else {
      notesStrip.classList.add("hidden");
    }

    // Step 1: Source & Target languages
    const langs = scan.languages || [];
    const srcSel = $("sel-source-lang");
    srcSel.innerHTML = langs.length
      ? langs.map((l) => `<option value="${escapeHtml(l.code)}">${escapeHtml(l.code)} — ${escapeHtml(l.label)}</option>`).join("")
      : `<option value="">لا توجد لغات مكتشفة</option>`;
    if (project.source_lang && langs.some((l) => l.code === project.source_lang)) {
      srcSel.value = project.source_lang;
    }

    const rec = langs.find((l) => l.recommended) || langs.find((l) => l.code !== srcSel.value) || langs[0];
    state.selectedTargetLang = (project.target_lang && langs.some((l) => l.code === project.target_lang))
      ? project.target_lang
      : (rec ? rec.code : "");

    const wrapToggle = $("wrap-new-lang-toggle");
    wrapToggle.classList.toggle("hidden", !scan.can_add_new_language);
    const chkNew = $("chk-create-new");
    chkNew.checked = Boolean(project.create_new_lang && scan.can_add_new_language);
    $("input-new-code").value = project.new_lang_code || (scan.engine_id === "renpy" ? "arabic" : "ar");
    syncNewLangUI();
    renderTargetLangCards();

    // Defaults per engine
    $("opt-shaping").checked = Boolean(info.default_shaping_required);
    $("opt-patch-font").checked = ["unity", "rpgmaker", "renpy", "unreal"].includes(scan.engine_id);
    if (scan.engine_id === "unity") {
      $("opt-font-note").textContent = "سيُبنى أطلس Unity SDF (1024×1024) ويُحقن في حزمة خط اللغة المستهدفة.";
    } else if (scan.engine_id === "unreal") {
      $("opt-font-note").textContent = "سيُحقن الخط العربي داخل ملفات .ufont في باتش ~mods/ArabicLocalization_P.pak دون لمس ملفات اللعبة الأصلية.";
    } else if (scan.engine_id === "renpy") {
      $("opt-font-note").textContent = "سيُنسخ الخط ويُولَّد ملف arabic_font.rpy تلقائياً داخل مجلد اللغة.";
    } else if (scan.engine_id === "rpgmaker") {
      $("opt-font-note").textContent = "سيُنسخ الخط ويُحدَّث gamefont.css مع حفظ النسخة الأصلية بـ SHA-256.";
    } else if (scan.engine_id === "unreal") {
      $("opt-font-note").textContent = "Unreal Engine يدعم الخطوط العربية غالباً عبر ICU/HarfBuzz.";
    } else {
      $("opt-font-note").textContent = "سيُنسخ الخط إلى مجلد fonts/ داخل اللعبة.";
    }

    updateBackupBadge(project);
    renderSheetSummary(project.sheet_summary || []);
    state.categories = [];
    state.selectedCategories = [];
    loadCategories(true);
    pollAgentStatus();
    $("import-result").classList.add("hidden");
    $("qa-issues").classList.add("hidden");
    $("qa-summary").textContent = "";
    $("patch-result").classList.add("hidden");

    switchTab("wizard");
    // Open directly on Step 2 if already extracted, else Step 1
    goToStep((project.sheet_summary || []).length ? 2 : 1);
    pollAiStatus();
  }

  function syncNewLangUI() {
    const isNew = $("chk-create-new").checked;
    $("input-new-code").classList.toggle("hidden", !isNew);
    $("target-lang-section").classList.toggle("hidden", isNew);
  }

  function renderTargetLangCards() {
    const langs = state.currentProject?.scan?.languages || [];
    const grid = $("target-langs-grid");
    if (!langs.length) {
      grid.innerHTML = `<div class="muted small">لم يُكتشف أي ملف لغة لهذا المجلد.</div>`;
      return;
    }
    grid.innerHTML = langs
      .map(
        (l) => `
        <button type="button" class="lang-card ${state.selectedTargetLang === l.code ? "selected" : ""}" data-tgt-lang="${escapeHtml(l.code)}">
          <div class="lang-card-code" dir="ltr">${escapeHtml(l.code)}</div>
          <div class="lang-card-sub">${l.file_count || 0} ملف ${l.has_isolated_font ? "· خط معزول" : ""}</div>
          ${l.recommended ? `<div><span class="badge badge-info">موصى بها</span></div>` : ""}
        </button>
      `
      )
      .join("");

    grid.querySelectorAll("[data-tgt-lang]").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.selectedTargetLang = btn.dataset.tgtLang;
        renderTargetLangCards();
      });
    });
  }

  function updateBackupBadge(project) {
    const count = Object.keys(project?.backup?.files || {}).length;
    const badge = $("ws-backup-badge");
    if (count > 0) {
      badge.textContent = `نسخة احتياطية محفوظة (${count} ملف)`;
      badge.className = "pill tier-very_easy";
    } else {
      badge.textContent = "تُحفظ تلقائياً عند التطبيق";
      badge.className = "pill";
    }
  }

  function updateApplySummary() {
    const p = state.currentProject;
    if (!p) return;
    const scan = p.scan || {};
    const isNew = $("chk-create-new").checked;
    const tgtLabel = isNew ? `لغة جديدة (${$("input-new-code").value.trim() || "ar"})` : (state.selectedTargetLang || "—");
    const sheets = p.sheet_summary || [];
    const total = sheets.reduce((a, s) => a + s.count, 0);
    const tr = sheets.reduce((a, s) => a + s.translated, 0);
    const pct = total ? ((tr / total) * 100).toFixed(1) : "0.0";
    const fontObj = state.fonts.find((f) => f.id === state.selectedFontId);

    $("sum-target-lang").textContent = tgtLabel;
    $("sum-progress").textContent = `${tr} / ${total} (${pct}%)`;
    $("sum-font").textContent = $("opt-patch-font").checked ? (fontObj?.name || "Amiri Regular") : "غير مضمّن";

    let method = "تعديل ملفات اللغة";
    if (scan.engine_id === "unreal" && (scan.engine_detail || "").includes("pak")) {
      method = "~mods/ArabicLocalization_P.pak";
    } else if (scan.engine_id === "unity") {
      method = "resources.assets + font bundle";
    } else if (scan.engine_id === "renpy") {
      method = `game/tl/${$("input-new-code").value.trim() || "arabic"}/`;
    } else if (scan.engine_id === "rpgmaker") {
      method = "data/*.json + gamefont.css";
    }
    $("sum-method").textContent = method;
  }

  function renderSheetSummary(summary) {
    const total = summary.reduce((a, s) => a + s.count, 0);
    const tr = summary.reduce((a, s) => a + s.translated, 0);
    const pct = total ? ((tr / total) * 100).toFixed(1) : "0.0";
    $("ws-progress-text").textContent = `${tr} من ${total} بند مترجم (${summary.length} ورقة)`;
    $("ws-progress-pct").textContent = `${pct}%`;
    $("ws-progress-fill").style.width = `${pct}%`;

    const list = $("sheets-list");
    if (!summary.length) {
      list.innerHTML = `<div class="muted small">لا توجد أوراق مستخرجة.</div>`;
      $("entries-container").innerHTML = `<div class="muted small empty-pad">استخرج النصوص من الخطوة 1.</div>`;
      $("entries-pager").classList.add("hidden");
      return;
    }

    list.innerHTML = summary
      .map(
        (s) => `
        <button class="sheet-btn ${state.currentSheet === s.name ? "active" : ""}" data-sheet="${escapeHtml(s.name)}">
          <span dir="ltr">${escapeHtml(s.name)}</span>
          <span class="muted small">${s.translated}/${s.count}</span>
        </button>
      `
      )
      .join("");

    list.querySelectorAll("[data-sheet]").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.currentSheet = btn.dataset.sheet;
        state.sheetOffset = 0;
        list.querySelectorAll(".sheet-btn").forEach((b) => b.classList.toggle("active", b === btn));
        loadSheetEntries();
      });
    });

    if (!state.currentSheet && summary.length) {
      state.currentSheet = summary[0].name;
      const first = list.querySelector(".sheet-btn");
      if (first) first.classList.add("active");
      loadSheetEntries();
    }
  }

  async function loadSheetEntries() {
    if (!state.currentProject || !state.currentSheet) return;
    const q = encodeURIComponent($("entry-search").value.trim());
    const mode = $("entry-filter-mode")?.value || "selected";
    const cats = (mode !== "all" && state.categories.length)
      ? encodeURIComponent(state.selectedCategories.join(","))
      : "";
    const catsParam = cats ? `&categories=${cats}` : "";
    if (mode !== "all" && state.categories.length && !state.selectedCategories.length && mode !== "translated") {
      $("entries-container").innerHTML = `<div class="muted small empty-pad">حدد فئة واحدة على الأقل لعرض بنودها.</div>`;
      $("entries-pager").classList.add("hidden");
      return;
    }
    const url = `/api/projects/${encodeURIComponent(state.currentProject.id)}/sheets/${encodeURIComponent(state.currentSheet)}?q=${q}&mode=${encodeURIComponent(mode)}${catsParam}&offset=${state.sheetOffset}&limit=${state.sheetLimit}`;
    try {
      const data = await apiJson(url);
      const entries = data.entries || [];
      const container = $("entries-container");
      if (!entries.length) {
        container.innerHTML = `<div class="muted small empty-pad">لا توجد بنود مطابقة.</div>`;
        $("entries-pager").classList.add("hidden");
        return;
      }
      container.innerHTML = entries
        .map(
          (e) => `
          <div class="entry-row">
            <div class="entry-head">
              <span dir="ltr"><strong>${escapeHtml(e.key)}</strong></span>
              <span dir="ltr">${escapeHtml((e.tags || []).join(" "))}</span>
            </div>
            <div class="entry-source" dir="ltr">${escapeHtml(e.source)}</div>
            <textarea class="input entry-tr" data-key="${escapeHtml(e.key)}" placeholder="اكتب الترجمة هنا...">${escapeHtml(e.translation || "")}</textarea>
          </div>
        `
        )
        .join("");

      container.querySelectorAll(".entry-tr").forEach((ta) => {
        ta.addEventListener("change", async () => {
          try {
            const res = await apiJson(
              `/api/projects/${encodeURIComponent(state.currentProject.id)}/sheets/${encodeURIComponent(state.currentSheet)}/entry`,
              { method: "POST", body: JSON.stringify({ key: ta.dataset.key, translation: ta.value }) }
            );
            state.currentProject.sheet_summary = res.sheet_summary;
            renderSheetSummary(res.sheet_summary);
          } catch (err) {
            showToast(err.message, true);
          }
        });
      });

      const end = Math.min(data.offset + entries.length, data.total);
      $("pager-info").textContent = `${data.offset + 1}–${end} من ${data.total}`;
      $("btn-prev-page").disabled = data.offset <= 0;
      $("btn-next-page").disabled = end >= data.total;
      $("entries-pager").classList.toggle("hidden", data.total <= data.limit);
    } catch (err) {
      showToast(err.message, true);
    }
  }

  async function extractTexts() {
    if (!state.currentProject) return;
    const btn = $("btn-extract");
    btn.disabled = true;
    btn.textContent = "جاري الاستخراج...";
    try {
      const data = await apiJson(`/api/projects/${encodeURIComponent(state.currentProject.id)}/extract`, {
        method: "POST",
        body: JSON.stringify({
          source_lang: $("sel-source-lang").value,
          target_lang: state.selectedTargetLang || $("sel-source-lang").value,
          create_new_lang: $("chk-create-new").checked,
          new_lang_code: $("input-new-code").value.trim(),
        }),
      });
      state.currentProject = data.project;
      state.currentSheet = null;
      renderSheetSummary(data.sheet_summary || []);
      if (data.categories) applyCategoriesData(data.categories, true);
      await loadProjects();
      showToast(`تم استخراج ${data.entry_count} بند من ${data.sheet_count} ورقة.`);
      goToStep(2);
    } catch (err) {
      showToast(err.message, true);
    } finally {
      btn.disabled = false;
      btn.textContent = "استخراج النصوص والمتابعة";
    }
  }

  async function exportFormat(fmt, extraPayload = {}) {
    if (!state.currentProject) return;
    try {
      const catPayload = state.categories.length ? { categories: state.selectedCategories } : {};
      if (state.categories.length && !state.selectedCategories.length) {
        throw new Error("حدد فئة واحدة على الأقل قبل التصدير.");
      }
      const res = await fetch(`/api/projects/${encodeURIComponent(state.currentProject.id)}/export`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ format: fmt, ...catPayload, ...extraPayload }),
      });
      if (!res.ok) {
        const err = await res.json().catch(() => ({}));
        throw new Error(err.error || "فشل التصدير");
      }
      const blob = await res.blob();
      const cd = res.headers.get("Content-Disposition") || "";
      const match = cd.match(/filename="([^"]+)"/);
      const filename = match ? match[1] : `translations_${fmt}`;
      const a = document.createElement("a");
      a.href = URL.createObjectURL(blob);
      a.download = filename;
      document.body.appendChild(a);
      a.click();
      a.remove();
      URL.revokeObjectURL(a.href);
      showToast(`تم تصدير ${filename}`);
    } catch (err) {
      showToast(err.message, true);
    }
  }

  async function importFile(file) {
    if (!state.currentProject || !file) return;
    try {
      const buf = await file.arrayBuffer();
      const res = await fetch(`/api/projects/${encodeURIComponent(state.currentProject.id)}/import`, {
        method: "POST",
        headers: {
          "X-Filename": encodeURIComponent(file.name),
          "X-Default-Sheet": encodeURIComponent(state.currentSheet || ""),
        },
        body: buf,
      });
      const data = await res.json();
      if (!res.ok) throw new Error(data.error || "فشل الاستيراد");
      const st = data.import_stats;
      const banner = $("import-result");
      banner.className = "result-banner";
      banner.textContent = `تم دمج ${st.filename}: حُدّث ${st.updated} بند، غير متطابق ${st.unmatched_keys}.`;
      banner.classList.remove("hidden");

      state.currentProject.sheet_summary = data.sheet_summary;
      renderSheetSummary(data.sheet_summary);
      if (data.categories) applyCategoriesData(data.categories, false);
      if (state.currentSheet) loadSheetEntries();
      renderValidation(data.validation);
      showToast("تم رفع ودمج الترجمة بنجاح.");
    } catch (err) {
      showToast(err.message, true);
    }
  }

  function renderValidation(val) {
    if (!val) return;
    const st = val.stats || {};
    $("qa-summary").textContent = `أخطاء وسوم: ${st.error_count || 0} · تحذيرات: ${st.warning_count || 0}`;
    const box = $("qa-issues");
    const all = [...(val.errors || []), ...(val.warnings || [])];
    if (!all.length) {
      box.classList.add("hidden");
      return;
    }
    box.innerHTML = all
      .slice(0, 100)
      .map(
        (it) => `<div class="qa-item qa-${escapeHtml(it.severity)}"><strong dir="ltr">${escapeHtml(it.sheet)}::${escapeHtml(it.key)}</strong> — ${escapeHtml(it.message_ar)}</div>`
      )
      .join("");
    box.classList.remove("hidden");
  }

  async function runValidate() {
    if (!state.currentProject) return;
    try {
      const data = await apiJson(`/api/projects/${encodeURIComponent(state.currentProject.id)}/validate`, {
        method: "POST",
        body: JSON.stringify({ check_tashkeel: true }),
      });
      renderValidation(data);
      showToast("اكتمل فحص الجودة.");
    } catch (err) {
      showToast(err.message, true);
    }
  }

  // ---- Settings ----
  async function loadSettings() {
    const data = await apiJson("/api/settings");
    state.settings = data.settings || {};
    applySettingsToUI();
  }

  function applySettingsToUI() {
    const s = state.settings || {};
    if ($("set-batch-size")) $("set-batch-size").value = s.default_batch_size || 30;
    if ($("set-workers")) $("set-workers").value = s.default_workers || 3;
    if ($("set-chunk-size")) $("set-chunk-size").value = s.default_chunk_size || 100;
    if ($("set-style-preset") && s.default_style_preset) $("set-style-preset").value = s.default_style_preset;
    if ($("set-font-id") && s.default_font_id) $("set-font-id").value = s.default_font_id;
    if ($("set-glossary")) $("set-glossary").value = s.default_glossary || "";
    if ($("set-skip-nontrans")) $("set-skip-nontrans").checked = s.default_skip_non_translatable !== false;
    if ($("set-no-think")) $("set-no-think").checked = Boolean(s.default_disable_thinking);

    // Pre-fill Step 2 defaults
    if ($("ai-batch-size")) $("ai-batch-size").value = s.default_batch_size || 30;
    if ($("ai-workers")) $("ai-workers").value = s.default_workers || 3;
    if ($("ai-skip-nontrans")) $("ai-skip-nontrans").checked = s.default_skip_non_translatable !== false;
    if ($("ai-no-think")) $("ai-no-think").checked = Boolean(s.default_disable_thinking);
    if ($("input-chunk-size")) $("input-chunk-size").value = s.default_chunk_size || 100;
    if ($("ai-style-preset") && s.default_style_preset) $("ai-style-preset").value = s.default_style_preset;
    if ($("agent-style-preset") && s.default_style_preset) $("agent-style-preset").value = s.default_style_preset;
    if ($("ai-glossary") && !$("ai-glossary").value.trim() && s.default_glossary) {
      $("ai-glossary").value = s.default_glossary;
    }
    if (s.default_font_id && state.fonts.some((f) => f.id === s.default_font_id)) {
      state.selectedFontId = s.default_font_id;
    }
    if (s.default_provider_id && state.providers.some((p) => p.id === s.default_provider_id)) {
      state.activeProviderId = s.default_provider_id;
    } else if (!state.activeProviderId && state.providers.length) {
      state.activeProviderId = state.providers[0].id;
    }
    renderActiveProviderBar();
  }

  async function saveSettings(extra = {}) {
    try {
      const payload = {
        default_provider_id: extra.default_provider_id ?? (state.settings.default_provider_id || state.activeProviderId || ""),
        default_batch_size: Number($("set-batch-size").value || 30),
        default_workers: Number($("set-workers").value || 3),
        default_chunk_size: Number($("set-chunk-size").value || 100),
        default_style_preset: $("set-style-preset").value,
        default_font_id: $("set-font-id").value,
        default_glossary: $("set-glossary").value,
        default_skip_non_translatable: $("set-skip-nontrans").checked,
        default_disable_thinking: $("set-no-think").checked,
      };
      const data = await apiJson("/api/settings", { method: "POST", body: JSON.stringify(payload) });
      state.settings = data.settings || {};
      applySettingsToUI();
      renderSavedProviders();
      showToast("تم حفظ إعدادات الاستوديو.");
    } catch (err) {
      showToast(err.message, true);
    }
  }

  // ---- Providers & AI Batch Translator ----
  function switchTranslateMode(mode) {
    document.querySelectorAll(".mode-btn").forEach((b) => {
      b.classList.toggle("active", b.dataset.tmode === mode);
    });
    document.querySelectorAll(".tmode-panel").forEach((p) => {
      p.classList.toggle("active", p.id === `tmode-${mode}`);
    });
  }

  async function loadProviders() {
    const data = await apiJson("/api/providers");
    state.providerTemplates = data.templates || [];
    state.providers = data.providers || [];
    state.stylePresets = data.styles || [];

    const styleOpts = state.stylePresets
      .map((s) => `<option value="${escapeHtml(s.id)}">${escapeHtml(s.label_ar)}</option>`)
      .join("");
    if ($("ai-style-preset")) $("ai-style-preset").innerHTML = styleOpts;
    if ($("agent-style-preset")) $("agent-style-preset").innerHTML = styleOpts;
    if ($("set-style-preset")) $("set-style-preset").innerHTML = styleOpts;

    renderProviderTemplates();
    renderSavedProviders();
    renderActiveProviderBar();
    if (!state.editingProviderId && state.providers.length) {
      editProvider(state.providers[0].id);
    }
  }

  function renderActiveProviderBar() {
    const sel = $("sel-active-provider");
    if (!sel) return;
    sel.innerHTML = state.providers.length
      ? state.providers
          .map((p) => `<option value="${escapeHtml(p.id)}">${escapeHtml(p.name)}</option>`)
          .join("")
      : `<option value="">أضف مورّداً من الإعدادات</option>`;
    if (state.activeProviderId && state.providers.some((p) => p.id === state.activeProviderId)) {
      sel.value = state.activeProviderId;
    } else if (state.providers.length) {
      state.activeProviderId = state.providers[0].id;
      sel.value = state.activeProviderId;
    }
    const cur = state.providers.find((p) => p.id === state.activeProviderId);
    if (cur && $("ai-active-model")) {
      $("ai-active-model").value = cur.model || "";
    }
  }

  function renderProviderTemplates() {
    const row = $("provider-templates-row");
    if (!row) return;
    row.innerHTML = state.providerTemplates
      .map(
        (t) => `
        <button type="button" class="chip-btn ${state.selectedTemplateId === t.id ? "active" : ""}" data-tpl-id="${escapeHtml(t.id)}">
          ${escapeHtml(t.name_ar)}
        </button>
      `
      )
      .join("");
    row.querySelectorAll("[data-tpl-id]").forEach((btn) => {
      btn.addEventListener("click", () => applyProviderTemplate(btn.dataset.tplId));
    });
  }

  function applyProviderTemplate(tplId) {
    const tpl = state.providerTemplates.find((t) => t.id === tplId);
    if (!tpl) return;
    state.selectedTemplateId = tplId;
    state.editingProviderId = "";
    $("prov-form-title").textContent = `إضافة مورّد جديد (${tpl.name_ar})`;
    $("prov-name").value = tpl.name_ar;
    $("prov-base-url").value = tpl.base_url || "";
    $("prov-api-key").value = "";
    $("prov-api-key").placeholder = tpl.kind === "local" ? "غير مطلوب للمحلي" : "أدخل مفتاح API";
    $("prov-model").value = (tpl.recommended_models || [])[0] || "";
    $("provider-template-note").textContent = tpl.note_ar || "";
    $("wrap-prov-key").classList.toggle("hidden", tpl.kind === "local");
    $("btn-delete-provider").classList.add("hidden");
    renderProviderTemplates();
    renderRecommendedModels(tpl);
    state.discoveredModels = [];
    renderDiscoveredModels();
  }

  function renderRecommendedModels(tpl) {
    const row = $("recommended-models-row");
    if (!row) return;
    const recs = tpl?.recommended_models || [];
    row.innerHTML = recs
      .map(
        (m) =>
          `<button type="button" class="chip-btn" dir="ltr" data-rec-model="${escapeHtml(m)}">${escapeHtml(m)}</button>`
      )
      .join("");
    row.querySelectorAll("[data-rec-model]").forEach((b) => {
      b.addEventListener("click", () => {
        $("prov-model").value = b.dataset.recModel;
      });
    });
  }

  function renderSavedProviders() {
    const grid = $("saved-providers-grid");
    if (!grid) return;
    if (!state.providers.length) {
      grid.innerHTML = `<div class="empty-state">لا توجد مورّدات محفوظة بعد. اختر قالباً بالأسفل وأضف أول مورّد.</div>`;
      return;
    }
    const defId = state.settings?.default_provider_id || "";
    grid.innerHTML = state.providers
      .map((p) => {
        const isDef = p.id === defId;
        const kindBadge = p.kind === "local" ? `<span class="badge tier-very_easy">محلي</span>` : `<span class="badge badge-info">سحابي</span>`;
        const keyBadge = p.kind === "local"
          ? `<span class="badge">بدون مفتاح</span>`
          : (p.has_api_key ? `<span class="badge tier-very_easy">مفتاح محفوظ</span>` : `<span class="badge tier-medium">بدون مفتاح</span>`);
        return `
          <div class="provider-card ${isDef ? "is-default" : ""}">
            <div class="font-card-title">${escapeHtml(p.name)}</div>
            <div class="badge-row">
              ${kindBadge}
              ${keyBadge}
              ${isDef ? `<span class="badge badge-info">الافتراضي</span>` : ""}
            </div>
            <div class="muted small" dir="ltr">${escapeHtml(p.base_url)}</div>
            <div class="muted small" dir="ltr">${p.model ? `Model: ${escapeHtml(p.model)}` : "لم يُحدد نموذج افتراضي"}</div>
            <div class="provider-card-actions">
              <button class="btn btn-secondary btn-sm" data-edit-prov="${escapeHtml(p.id)}">تعديل</button>
              ${isDef ? "" : `<button class="btn btn-secondary btn-sm" data-default-prov="${escapeHtml(p.id)}">تعيين كافتراضي</button>`}
              <button class="btn btn-danger btn-sm" data-del-prov="${escapeHtml(p.id)}">حذف</button>
            </div>
          </div>
        `;
      })
      .join("");

    grid.querySelectorAll("[data-edit-prov]").forEach((b) => b.addEventListener("click", () => editProvider(b.dataset.editProv)));
    grid.querySelectorAll("[data-default-prov]").forEach((b) => b.addEventListener("click", () => saveSettings({ default_provider_id: b.dataset.defaultProv })));
    grid.querySelectorAll("[data-del-prov]").forEach((b) => b.addEventListener("click", () => deleteProvider(b.dataset.delProv)));
  }

  function editProvider(pid) {
    const p = state.providers.find((x) => x.id === pid);
    if (!p) return;
    state.editingProviderId = p.id;
    state.selectedTemplateId = p.template_id || "custom";
    const tpl = state.providerTemplates.find((t) => t.id === state.selectedTemplateId);
    $("prov-form-title").textContent = `تعديل المورّد: ${p.name}`;
    $("prov-name").value = p.name || "";
    $("prov-base-url").value = p.base_url || "";
    $("prov-api-key").value = "";
    $("prov-api-key").placeholder = p.has_api_key
      ? `محفوظ (${p.api_key_masked}) — اتركه فارغاً للإبقاء عليه`
      : "أدخل مفتاح API";
    $("prov-model").value = p.model || "";
    $("provider-template-note").textContent = tpl?.note_ar || "";
    $("wrap-prov-key").classList.toggle("hidden", tpl?.kind === "local");
    $("btn-delete-provider").classList.remove("hidden");
    renderProviderTemplates();
    renderRecommendedModels(tpl);
  }

  async function saveProvider() {
    try {
      const payload = {
        id: state.editingProviderId || "",
        template_id: state.selectedTemplateId,
        name: $("prov-name").value.trim(),
        base_url: $("prov-base-url").value.trim(),
        api_key: $("prov-api-key").value.trim(),
        model: $("prov-model").value.trim(),
      };
      const data = await apiJson("/api/providers", {
        method: "POST",
        body: JSON.stringify(payload),
      });
      state.providers = data.providers || [];
      editProvider(data.provider.id);
      if (!state.activeProviderId) state.activeProviderId = data.provider.id;
      renderSavedProviders();
      renderActiveProviderBar();
      showToast(`تم حفظ المورّد: ${data.provider.name}`);
    } catch (err) {
      showToast(err.message, true);
    }
  }

  async function deleteProvider(pidArg) {
    const pid = typeof pidArg === "string" ? pidArg : state.editingProviderId;
    if (!pid) return;
    if (!confirm("هل تريد حذف هذا المورّد المحفوظ؟")) return;
    try {
      const data = await apiJson(`/api/providers/${encodeURIComponent(pid)}`, {
        method: "DELETE",
      });
      state.providers = data.providers || [];
      if (state.editingProviderId === pid) state.editingProviderId = state.providers[0]?.id || "";
      if (state.activeProviderId === pid) state.activeProviderId = state.providers[0]?.id || "";
      renderSavedProviders();
      renderActiveProviderBar();
      if (state.editingProviderId) editProvider(state.editingProviderId);
      showToast("تم حذف المورّد.");
    } catch (err) {
      showToast(err.message, true);
    }
  }

  function renderDiscoveredModels() {
    const query = ($("input-model-search")?.value || "").trim().toLowerCase();
    const list = state.discoveredModels.filter(
      (m) => !query || m.id.toLowerCase().includes(query) || (m.name || "").toLowerCase().includes(query)
    );
    const dl = $("discovered-models-datalist");
    if (dl) {
      dl.innerHTML = list
        .slice(0, 300)
        .map((m) => `<option value="${escapeHtml(m.id)}">${escapeHtml(m.name || m.id)}</option>`)
        .join("");
    }
    const sel = $("sel-discovered-models");
    if (sel) {
      sel.classList.toggle("hidden", state.discoveredModels.length === 0);
      sel.innerHTML = list
        .slice(0, 200)
        .map((m) => `<option value="${escapeHtml(m.id)}">${escapeHtml(m.id)}</option>`)
        .join("");
    }
  }

  async function discoverProviderModels() {
    const btn = $("btn-discover-models");
    btn.disabled = true;
    $("discover-models-status").textContent = "جاري الاكتشاف...";
    try {
      const data = await apiJson("/api/providers/discover-models", {
        method: "POST",
        body: JSON.stringify({
          provider_id: state.editingProviderId || "",
          base_url: $("prov-base-url").value.trim(),
          api_key: $("prov-api-key").value.trim(),
        }),
      });
      state.discoveredModels = data.models || [];
      renderDiscoveredModels();
      $("discover-models-status").textContent = `تم اكتشاف ${data.count} نموذج.`;
      if (state.discoveredModels.length && !$("prov-model").value.trim()) {
        $("prov-model").value = state.discoveredModels[0].id;
      }
      showToast(`تم اكتشاف ${data.count} نموذج متاح.`);
    } catch (err) {
      $("discover-models-status").textContent = err.message;
      showToast(err.message, true);
    } finally {
      btn.disabled = false;
    }
  }

  function renderAiStatus(st) {
    if (!st || st.state === "idle") {
      $("ai-status-box").classList.add("hidden");
      $("btn-ai-pause").classList.add("hidden");
      $("btn-ai-stop").classList.add("hidden");
      $("btn-ai-start").disabled = false;
      return;
    }
    $("ai-status-box").classList.remove("hidden");
    const active = st.state === "running" || st.state === "paused";
    const stopping = st.state === "stopping";
    $("btn-ai-start").disabled = active || stopping;
    $("btn-ai-pause").classList.toggle("hidden", !active);
    $("btn-ai-stop").classList.toggle("hidden", !active);
    $("btn-ai-pause").textContent = st.state === "paused" ? "استئناف" : "إيقاف مؤقت";

    const skipTxt = st.skipped_non_translatable > 0 ? ` · تخطي ${st.skipped_non_translatable}` : "";
    const labels = {
      running: `جاري الترجمة (${st.workers || 1} عمال · ${st.batches_done}/${st.batches_total} دفعة · حُدّث ${st.updated_entries}${skipTxt})`,
      paused: `متوقف مؤقتاً (${st.workers || 1} عمال · ${st.batches_done}/${st.batches_total} دفعة)`,
      stopping: `جاري إيقاف النموذج وإغلاق الاتصالات النشطة...`,
      completed: `اكتملت المهمة! حُدّث ${st.updated_entries} بنداً (${st.workers || 1} عمال${skipTxt})`,
      stopped: `توقفت المهمة بأمان وحُفظ ${st.updated_entries} بنداً`,
      error: `خطأ: ${st.error || "غير معروف"}`,
    };
    $("ai-status-label").textContent = labels[st.state] || st.state;
    $("ai-status-pct").textContent = `${st.progress_pct || 0}%`;
    $("ai-progress-fill").style.width = `${st.progress_pct || 0}%`;
    $("ai-logs-box").textContent = (st.recent_logs || []).join("\n");
  }

  async function pollAiStatus() {
    clearTimeout(state.aiPollTimer);
    if (!state.currentProject) return;
    try {
      const data = await apiJson(`/api/projects/${encodeURIComponent(state.currentProject.id)}/ai-translate/status`);
      renderAiStatus(data.status);
      if (data.sheet_summary && data.sheet_summary.length) {
        state.currentProject.sheet_summary = data.sheet_summary;
        renderSheetSummary(data.sheet_summary);
      }
      if (data.categories && data.categories.length) {
        applyCategoriesData(data.categories, false);
      }
      if (data.status && ["running", "paused", "stopping"].includes(data.status.state)) {
        state.aiPollTimer = setTimeout(pollAiStatus, 900);
      } else if (data.status && ["completed", "stopped"].includes(data.status.state) && state.currentSheet) {
        loadSheetEntries();
      }
    } catch {
      // ignore transient poll errors
    }
  }

  async function startAiTranslation() {
    if (!state.currentProject) return;
    const pid = $("sel-active-provider").value || state.activeProviderId;
    const model = $("ai-active-model").value.trim();
    if (!pid) return showToast("أضف مورّداً أولاً من صفحة الإعدادات.", true);
    if (state.categories.length && !state.selectedCategories.length) {
      return showToast("حدد فئة واحدة على الأقل قبل بدء الترجمة.", true);
    }
    try {
      const data = await apiJson(`/api/projects/${encodeURIComponent(state.currentProject.id)}/ai-translate/start`, {
        method: "POST",
        body: JSON.stringify({
          provider_id: pid,
          model,
          batch_size: Number($("ai-batch-size").value || 30),
          workers: Number($("ai-workers").value || 3),
          max_entries: Number($("ai-max-entries").value || 0),
          deduplicate: $("ai-deduplicate").checked,
          skip_non_translatable: $("ai-skip-nontrans").checked,
          disable_thinking: $("ai-no-think").checked,
          style_preset: $("agent-style-preset")?.value || $("ai-style-preset").value,
          glossary: $("ai-glossary").value,
          categories: state.categories.length ? state.selectedCategories : null,
        }),
      });
      renderAiStatus(data.status);
      showToast("بدأت الترجمة بالدفعات في الخلفية.");
      pollAiStatus();
    } catch (err) {
      showToast(err.message, true);
    }
  }

  async function controlAiTranslation(action) {
    if (!state.currentProject) return;
    try {
      const data = await apiJson(`/api/projects/${encodeURIComponent(state.currentProject.id)}/ai-translate/control`, {
        method: "POST",
        body: JSON.stringify({ action }),
      });
      renderAiStatus(data.status);
      if ((action === "pause" && data.status.state === "running") || action === "stop") {
        pollAiStatus();
      }
    } catch (err) {
      showToast(err.message, true);
    }
  }

  // ---- LangChain Context-Aware Agent ----
  function renderAgentQuestions(questions, forceRebuild = false) {
    const list = questions || [];
    if ($("agent-questions-count")) $("agent-questions-count").textContent = String(list.length);
    const box = $("agent-questions-list");
    if (!box) return;

    const sig = list.map((q) => q.id).join("|");
    if (!forceRebuild && sig === state.agentQuestionsSig && box.children.length) {
      // Do not clobber DOM while user is typing or selecting inside existing question cards!
      return;
    }

    // Preserve unsaved user drafts + focus/cursor across re-renders (e.g. when a new question arrives)
    const activeEl = document.activeElement;
    const activeId = activeEl && activeEl.id && activeEl.id.startsWith("q-draft-") ? activeEl.id : "";
    const selStart = activeId && typeof activeEl.selectionStart === "number" ? activeEl.selectionStart : null;
    const selEnd = activeId && typeof activeEl.selectionEnd === "number" ? activeEl.selectionEnd : null;
    box.querySelectorAll("textarea[id^='q-draft-']").forEach((ta) => {
      const qid = ta.id.slice("q-draft-".length);
      state.agentDrafts[qid] = ta.value;
    });

    state.agentQuestionsSig = sig;
    if (!list.length) {
      box.innerHTML = `<div class="muted small">لا توجد أسئلة معلقة حالياً. أي سطر غامض أو صعب سيظهر هنا بدلاً من تخمين ترجمة خاطئة.</div>`;
      return;
    }

    box.innerHTML = list
      .map((q) => {
        const currentVal = Object.prototype.hasOwnProperty.call(state.agentDrafts, q.id)
          ? state.agentDrafts[q.id]
          : (q.draft || "");
        const isGender = q.reason_code === "CHARACTER_GENDER";
        const quickBtns = isGender
          ? `<div style="display:flex;gap:6px;flex-wrap:wrap;">
              <button type="button" class="btn btn-secondary btn-sm" data-q-gender="${escapeHtml(q.id)}" data-gender-val="ذكر">ذكر</button>
              <button type="button" class="btn btn-secondary btn-sm" data-q-gender="${escapeHtml(q.id)}" data-gender-val="أنثى">أنثى</button>
              <button type="button" class="btn btn-secondary btn-sm" data-q-gender="${escapeHtml(q.id)}" data-gender-val="محايد">محايد</button>
            </div>`
          : "";
        return `
        <div class="qa-item" style="flex-direction:column;align-items:stretch;gap:6px;margin-bottom:8px;padding:10px;border:1px solid rgba(255,255,255,0.12);border-radius:8px;">
          <div style="display:flex;justify-content:space-between;gap:8px;align-items:center;">
            <strong dir="ltr">${escapeHtml(q.sheet)}::${escapeHtml(q.key)}</strong>
            <span class="badge tier-medium">${escapeHtml(q.reason_code || "ASK")}</span>
          </div>
          <div class="muted small" dir="ltr" style="white-space:pre-wrap;">${escapeHtml(q.source)}</div>
          <div class="small" style="color:#ffd166;">${escapeHtml(q.question_ar)}</div>
          ${quickBtns}
          <textarea class="input textarea" rows="2" id="q-draft-${escapeHtml(q.id)}" placeholder="${isGender ? "مثال: كودي | ذكر" : "اكتب الترجمة المعتمدة..."}">${escapeHtml(currentVal)}</textarea>
          <div style="display:flex;gap:8px;">
            <button type="button" class="btn btn-primary btn-sm" data-q-save="${escapeHtml(q.id)}">اعتماد وحفظ</button>
            <button type="button" class="btn btn-secondary btn-sm" data-q-dismiss="${escapeHtml(q.id)}">${isGender ? "ليس شخصية (نقل للمستبعدة)" : "تجاهل"}</button>
          </div>
        </div>
      `;
      })
      .join("");

    box.querySelectorAll("textarea[id^='q-draft-']").forEach((ta) => {
      const qid = ta.id.slice("q-draft-".length);
      ta.addEventListener("input", () => {
        state.agentDrafts[qid] = ta.value;
      });
    });
    box.querySelectorAll("[data-q-gender]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const qid = btn.dataset.qGender;
        const genderVal = btn.dataset.genderVal;
        const ta = $(`q-draft-${qid}`);
        if (!ta) return;
        const baseName = (ta.value.split("|")[0] || "").trim();
        ta.value = baseName ? `${baseName} | ${genderVal}` : genderVal;
        state.agentDrafts[qid] = ta.value;
        ta.focus();
      });
    });
    box.querySelectorAll("[data-q-save]").forEach((btn) => {
      btn.addEventListener("click", () => answerAgentQuestion(btn.dataset.qSave, false));
    });
    box.querySelectorAll("[data-q-dismiss]").forEach((btn) => {
      btn.addEventListener("click", () => answerAgentQuestion(btn.dataset.qDismiss, true));
    });

    if (activeId) {
      const restored = $(activeId);
      if (restored) {
        restored.focus();
        if (selStart !== null && selEnd !== null) {
          try {
            restored.setSelectionRange(selStart, selEnd);
          } catch {
            // ignore selection errors
          }
        }
      }
    }
  }

  function renderAgentCharacters(characters) {
    const map = characters || {};
    const entries = Object.values(map).sort((a, b) => (b.mentions || 0) - (a.mentions || 0));
    if ($("agent-characters-count")) $("agent-characters-count").textContent = String(entries.length);
    const box = $("agent-characters-list");
    if (!box) return;
    const sig = entries.map((c) => `${c.name}:${c.arabic_name || ""}:${c.gender || ""}:${c.confirmed ? 1 : 0}:${c.mentions || 0}`).join("|");
    if (sig === state.agentCharsSig && box.children.length) return;
    state.agentCharsSig = sig;
    if (!entries.length) {
      box.innerHTML = `<span class="muted small">لم تُكتشف شخصيات بعد — ستظهر هنا تلقائياً عند بدء الوكيل.</span>`;
      return;
    }
    const gMap = { male: "ذكر", female: "أنثى", neutral: "محايد", unknown: "غير واضح" };
    const srcIcon = { fandom: "🌐", wikipedia: "🌐", user: "✓", llm: "🤖", heuristic: "🔍" };
    box.innerHTML = entries
      .slice(0, 60)
      .map((c) => {
        const gLabel = gMap[c.gender] || "غير واضح";
        const cls = c.confirmed ? "tier-very_easy" : (c.gender === "unknown" ? "tier-medium" : "badge-info");
        const arPart = c.arabic_name ? ` (${escapeHtml(c.arabic_name)})` : "";
        const icon = srcIcon[c.source] || "";
        const modeTip = c.match_mode === "strict_slot" ? " · strict_slot" : "";
        return `<span class="badge ${cls}" title="المصدر: ${escapeHtml(c.source || "local")} · الظهور: ${escapeHtml(String(c.mentions || 0))}${modeTip}">${icon} ${escapeHtml(c.name)}${arPart} · ${gLabel}${c.confirmed ? " ✓" : ""}</span>`;
      })
      .join("");
  }

  function renderHarnessPipeline(st) {
    const dp = st.discovery_profile || {};
    const ws = dp.wiki_source || {};
    const hasChars = Object.keys(st.characters || {}).length > 0;
    const hasWiki = Boolean(dp.wiki_used);
    const hasLoop = st.state === "running" || st.state === "completed" || (st.last_eval && st.last_eval.items_processed > 0);

    const setPipe = (id, stateCls) => {
      const el = $(id);
      if (!el) return;
      el.classList.remove("tier-very_easy", "badge-info", "tier-medium");
      if (stateCls) el.classList.add(stateCls);
    };
    setPipe("pipe-local", hasChars ? "tier-very_easy" : "");
    setPipe("pipe-wiki", hasWiki ? "tier-very_easy" : (dp.updated_at ? "tier-medium" : ""));
    setPipe("pipe-match", hasChars ? "tier-very_easy" : "");
    setPipe("pipe-loop", st.state === "running" ? "badge-info" : (hasLoop ? "tier-very_easy" : ""));

    const wBadge = $("agent-wiki-badge");
    if (wBadge) {
      if (hasWiki) {
        wBadge.textContent = `${ws.provider || "Wiki"} · ${ws.overlap_hits || 0} تطابق ✓`;
        wBadge.className = "badge tier-very_easy";
      } else if (dp.updated_at) {
        wBadge.textContent = "اكتشاف أوفلاين";
        wBadge.className = "badge tier-medium";
      } else {
        wBadge.textContent = "غير مفحوصة بعد";
        wBadge.className = "badge badge-info";
      }
    }

    const ls = st.library_summary;
    const statBox = $("agent-library-stats");
    if (statBox && ls) {
      statBox.innerHTML = [
        `<span class="badge">شخصيات: ${escapeHtml(String(ls.characters_total || 0))}</span>`,
        `<span class="badge badge-info">من الويكي: ${escapeHtml(String(ls.characters_from_wiki || 0))}</span>`,
        `<span class="badge tier-very_easy">مؤكّدة: ${escapeHtml(String(ls.characters_confirmed || 0))}</span>`,
        `<span class="badge tier-medium">جنس غير واضح: ${escapeHtml(String(ls.characters_unknown_gender || 0))}</span>`,
        `<span class="badge">أماكن/أحداث مستبعدة: ${escapeHtml(String(ls.places_total || 0))}</span>`,
      ].join("");
    }
  }

  function renderAgentStatus(st) {
    if (!st) return;
    if ($("agent-lc-badge")) {
      $("agent-lc-badge").textContent = st.langchain_available ? "LangChain جاهز" : "LangChain غير مثبت";
    }
    if ($("agent-context-notes") && !$("agent-context-notes").value.trim() && st.context_notes) {
      const marker = "\n\n[Character voice notes]\n";
      const splitAt = st.context_notes.indexOf(marker);
      $("agent-context-notes").value = splitAt >= 0 ? st.context_notes.slice(0, splitAt) : st.context_notes;
      if ($("agent-voice-notes") && splitAt >= 0) $("agent-voice-notes").value = st.context_notes.slice(splitAt + marker.length);
    }
    renderAgentCharacters(st.characters || {});
    renderHarnessPipeline(st);
    renderAgentQuestions(st.pending_questions || []);

    const ignoredList = (st.discovery_profile && st.discovery_profile.events_or_objects_to_ignore) || [];
    if ($("agent-ignored-count")) $("agent-ignored-count").textContent = String(ignoredList.length);
    const ignBox = $("agent-ignored-list");
    if (ignBox) {
      ignBox.innerHTML = ignoredList.length
        ? ignoredList.slice(0, 60).map((w) => `<span class="badge">${escapeHtml(w)}</span>`).join("")
        : `<span class="muted small">لا توجد عناصر مستبعدة بعد — اضغط «اكتشاف الشخصيات والنمط بالوكيل».</span>`;
    }

    const discEl = $("agent-discovery-summary");
    if (discEl) {
      const dp = st.discovery_profile;
      if (dp && (dp.key_speaker_regex || dp.dialogue_pattern_note || (dp.events_or_objects_to_ignore || []).length)) {
        const parts = [];
        if (dp.wiki_used) parts.push("تم الاستعانة بويكيبيديا");
        if (dp.key_speaker_regex) parts.push(`Regex: ${dp.key_speaker_regex}`);
        if ((dp.events_or_objects_to_ignore || []).length) {
          parts.push(`استبعاد ${dp.events_or_objects_to_ignore.length} حدث/عنصر`);
        }
        if (dp.dialogue_pattern_note) parts.push(dp.dialogue_pattern_note);
        discEl.textContent = `نمط الشخصيات المكتشف: ${parts.join(" · ")}`;
        discEl.classList.remove("hidden");
      } else {
        discEl.classList.add("hidden");
      }
    }

    const lastEl = $("agent-last-eval");
    if (lastEl) {
      if (st.last_eval && st.last_eval.items_processed > 0) {
        const ev = st.last_eval;
        lastEl.textContent =
          `آخر تقييم (${ev.model || ""}): قبول أولي ${ev.initial_pass_rate || 0}% · قبول نهائي ${ev.final_pass_rate || 0}% · ` +
          `جودة ${ev.avg_score || 0}/100 · إصلاح ذاتي ${ev.self_fixed || 0} · أسئلة ${ev.questions_added || 0} · ${ev.workers || 1} ثريد`;
        lastEl.classList.remove("hidden");
      } else {
        lastEl.classList.add("hidden");
      }
    }

    const box = $("agent-status-box");
    if (!box) return;
    if (st.state === "idle") {
      box.classList.add("hidden");
      $("btn-agent-pause").classList.add("hidden");
      $("btn-agent-stop").classList.add("hidden");
      $("btn-agent-start").disabled = false;
      $("btn-agent-fix-defects").disabled = false;
      return;
    }
    box.classList.remove("hidden");
    const active = st.state === "running" || st.state === "paused";
    const stopping = st.state === "stopping";
    $("btn-agent-start").disabled = active || stopping;
    $("btn-agent-fix-defects").disabled = active || stopping;
    $("btn-agent-pause").classList.toggle("hidden", !active);
    $("btn-agent-stop").classList.toggle("hidden", !active);
    $("btn-agent-pause").textContent = st.state === "paused" ? "استئناف" : "إيقاف مؤقت";

    const labels = {
      running: `الوكيل يعمل (${st.workers || 1} ثريد · دفعة ${st.scenes_done}/${st.scenes_total} · حُدّث ${st.updated_entries})`,
      paused: `الوكيل متوقف مؤقتاً (${st.workers || 1} ثريد · دفعة ${st.scenes_done}/${st.scenes_total})`,
      stopping: `جاري إيقاف الوكيل ودمج سجل WAL بأمان...`,
      completed: `اكتمل الوكيل! حُدّث ${st.updated_entries} سطراً (${st.workers || 1} ثريد)`,
      stopped: `توقف الوكيل بأمان — حُفظ ${st.updated_entries} سطراً`,
      error: `خطأ: ${st.error || "غير معروف"}`,
    };
    $("agent-status-label").textContent = labels[st.state] || st.state;
    $("agent-status-pct").textContent = `${st.progress_pct || 0}%`;
    $("agent-progress-fill").style.width = `${st.progress_pct || 0}%`;

    const strip = $("agent-metrics-strip");
    if (strip) {
      strip.innerHTML = [
        `<span class="badge">الجودة: ${escapeHtml(String(st.avg_score ?? 0))}/100</span>`,
        `<span class="badge">إصلاح ذاتي: ${escapeHtml(String(st.self_fixed || 0))}</span>`,
        `<span class="badge">أسئلة: ${escapeHtml(String(st.questions_added || 0))}</span>`,
        `<span class="badge">شخصيات: ${escapeHtml(String(st.characters_discovered || Object.keys(st.characters || {}).length))}</span>`,
        `<span class="badge tier-very_easy">KV-Cache · WAL</span>`,
      ].join("");
    }
    $("agent-logs-box").textContent = (st.recent_logs || []).join("\n");
  }

  async function pollAgentStatus() {
    clearTimeout(state.agentPollTimer);
    if (!state.currentProject) return;
    try {
      const data = await apiJson(`/api/projects/${encodeURIComponent(state.currentProject.id)}/agent/status`);
      renderAgentStatus(data.status);
      if (data.sheet_summary && data.sheet_summary.length) {
        state.currentProject.sheet_summary = data.sheet_summary;
        renderSheetSummary(data.sheet_summary);
      }
      if (data.categories && data.categories.length) {
        applyCategoriesData(data.categories, false);
      }
      if (data.status && ["running", "paused", "stopping"].includes(data.status.state)) {
        state.agentPollTimer = setTimeout(pollAgentStatus, 1000);
      }
    } catch {
      // ignore transient poll errors
    }
  }

  async function loadAgentInspector() {
    if (!state.currentProject) return;
    const styleP = $("agent-style-preset")?.value || $("ai-style-preset")?.value || "natural_ar";
    try {
      const data = await apiJson(
        `/api/projects/${encodeURIComponent(state.currentProject.id)}/agent/inspector?style_preset=${encodeURIComponent(styleP)}`
      );
      const tBox = $("agent-tools-list");
      if (tBox) {
        const catColor = { online: "badge-info", local: "", state: "tier-very_easy", safety: "tier-very_easy", hitl: "tier-medium" };
        tBox.innerHTML = (data.tools || [])
          .map(
            (t) => `
            <div class="qa-item" style="flex-direction:column;align-items:stretch;gap:4px;margin-bottom:6px;padding:8px 10px;border:1px solid rgba(255,255,255,0.1);border-radius:8px;">
              <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;">
                <strong dir="ltr">${escapeHtml(t.name)}(${escapeHtml((t.parameters || []).join(", "))})</strong>
                <span class="badge ${catColor[t.category] || ""}">${escapeHtml(t.label_ar)}</span>
              </div>
              <div class="muted small">${escapeHtml(t.description_ar)}</div>
            </div>
          `
          )
          .join("");
      }
      if ($("agent-live-sys-prompt")) $("agent-live-sys-prompt").textContent = data.translation_system_prompt || "";
      if ($("agent-discovery-prompt")) $("agent-discovery-prompt").textContent = data.discovery_system_prompt || "";
    } catch (err) {
      showToast(err.message, true);
    }
  }

  async function runAgentDiscovery() {
    if (!state.currentProject) return;
    const pid = $("sel-active-provider").value || state.activeProviderId;
    const model = $("ai-active-model").value.trim();
    if (!pid) return showToast("أضف مورّداً أولاً من صفحة الإعدادات.", true);
    const btn = $("btn-agent-discover");
    const origTxt = btn.textContent;
    btn.disabled = true;
    btn.textContent = "جاري الاكتشاف...";
    try {
      const data = await apiJson(`/api/projects/${encodeURIComponent(state.currentProject.id)}/agent/discover-characters`, {
        method: "POST",
        body: JSON.stringify({
          provider_id: pid,
          model,
          use_web_lookup: true,
          disable_thinking: $("ai-no-think").checked,
          categories: state.categories.length ? state.selectedCategories : null,
        }),
      });
      renderAgentCharacters(data.characters || {});
      renderAgentQuestions(data.pending_questions || [], true);
      const discEl = $("agent-discovery-summary");
      if (discEl && data.discovery_profile) {
        const dp = data.discovery_profile;
        const ws = dp.wiki_source || {};
        const wikiLabel = dp.wiki_used ? ` · ${ws.provider || "Wiki"} (${ws.overlap_hits || 0} تطابق) ✓` : "";
        discEl.textContent =
          `تم اكتشاف ${data.characters_count} شخصية حقيقية · استبعاد ${data.ignored_events_count} مكان/حدث` +
          wikiLabel +
          (dp.key_speaker_regex ? ` · Regex: ${dp.key_speaker_regex}` : "");
        discEl.classList.remove("hidden");
      }
      showToast(`اكتُشفت ${data.characters_count} شخصية (${data.unclear_gender_count} تحتاج تأكيد الجنس).`);
    } catch (err) {
      showToast(err.message, true);
    } finally {
      btn.disabled = false;
      btn.textContent = origTxt;
    }
  }

  async function scanAgentDefects() {
    if (!state.currentProject) return;
    const banner = $("agent-defects-summary");
    try {
      const cats = state.selectedCategories.length ? `?categories=${encodeURIComponent(state.selectedCategories.join(","))}` : "";
      const data = await apiJson(`/api/projects/${encodeURIComponent(state.currentProject.id)}/agent/defects${cats}`);
      const details = Object.entries(data.by_reason || {})
        .map(([k, v]) => `${k}: ${v}`)
        .join(" · ");
      banner.textContent = data.total_defective
        ? `تم اكتشاف ${data.total_defective} سطراً معيباً (${details}). اضغط «إصلاح المعيبة فقط» لإصلاحها بالوكيل.`
        : "ممتاز! لا توجد عيوب هيكلية مكتشفة في النصوص المترجمة.";
      banner.classList.remove("hidden");
    } catch (err) {
      showToast(err.message, true);
    }
  }

  async function startAgent(mode = "untranslated") {
    if (!state.currentProject) return;
    const pid = $("sel-active-provider").value || state.activeProviderId;
    const model = $("ai-active-model").value.trim();
    if (!pid) return showToast("أضف مورّداً أولاً من صفحة الإعدادات.", true);
    if (state.categories.length && !state.selectedCategories.length) {
      return showToast("حدد فئة واحدة على الأقل قبل بدء الوكيل.", true);
    }
    try {
      const data = await apiJson(`/api/projects/${encodeURIComponent(state.currentProject.id)}/agent/start`, {
        method: "POST",
        body: JSON.stringify({
          provider_id: pid,
          model,
          mode,
          scene_batch_size: Number($("agent-scene-batch").value || 24),
          workers: Number($("agent-workers")?.value || 4),
          max_entries: Number($("agent-max-entries").value || 0),
          style_preset: $("agent-style-preset")?.value || $("ai-style-preset").value,
          context_notes: [
            $("agent-context-notes").value.trim(),
            $("agent-voice-notes")?.value.trim() ? `[Character voice notes]\n${$("agent-voice-notes").value.trim()}` : "",
          ].filter(Boolean).join("\n\n"),
          glossary: $("ai-glossary").value,
          disable_thinking: $("ai-no-think").checked,
          categories: state.categories.length ? state.selectedCategories : null,
        }),
      });
      renderAgentStatus(data.status);
      showToast(mode === "defective_only" ? "بدأ الوكيل إصلاح السطور المعيبة." : "بدأ وكيل LangChain العمل في الخلفية.");
      pollAgentStatus();
    } catch (err) {
      showToast(err.message, true);
    }
  }

  async function controlAgent(action) {
    if (!state.currentProject) return;
    try {
      const data = await apiJson(`/api/projects/${encodeURIComponent(state.currentProject.id)}/agent/control`, {
        method: "POST",
        body: JSON.stringify({ action }),
      });
      renderAgentStatus(data.status);
      if ((action === "pause" && data.status.state === "running") || action === "stop") {
        pollAgentStatus();
      }
    } catch (err) {
      showToast(err.message, true);
    }
  }

  async function clearAllAgentQuestions() {
    if (!state.currentProject) return;
    if (!confirm("هل تريد مسح جميع أسئلة الوكيل المعلّقة حالياً؟")) return;
    try {
      const data = await apiJson(`/api/projects/${encodeURIComponent(state.currentProject.id)}/agent/questions/clear`, {
        method: "POST",
        body: JSON.stringify({}),
      });
      state.agentDrafts = {};
      renderAgentQuestions([], true);
      showToast(`تم مسح ${data.cleared || 0} سؤالاً.`);
    } catch (err) {
      showToast(err.message, true);
    }
  }

  async function answerAgentQuestion(qid, dismiss) {
    if (!state.currentProject) return;
    const draftEl = $(`q-draft-${qid}`);
    const translation = draftEl ? draftEl.value.trim() : "";
    try {
      const data = await apiJson(`/api/projects/${encodeURIComponent(state.currentProject.id)}/agent/questions/answer`, {
        method: "POST",
        body: JSON.stringify({ question_id: qid, translation, dismiss }),
      });
      delete state.agentDrafts[qid];
      renderAgentQuestions(data.pending_questions || [], true);
      if (data.sheet_summary) renderSheetSummary(data.sheet_summary);
      if (data.categories) applyCategoriesData(data.categories, false);
      showToast(dismiss ? "تم تجاهل السؤال." : "تم اعتماد الترجمة وحفظها.");
    } catch (err) {
      showToast(err.message, true);
    }
  }

  // ---- Smart Categories ----
  function applyCategoriesData(cats, resetSelection) {
    state.categories = cats || [];
    if (resetSelection || !state.selectedCategories.length) {
      const defaults = state.categories.filter((c) => c.default_selected && c.total > 0).map((c) => c.id);
      state.selectedCategories = defaults.length ? defaults : state.categories.filter((c) => c.total > 0).map((c) => c.id);
    }
    renderCategories();
  }

  async function loadCategories(resetSelection = false) {
    if (!state.currentProject) return;
    try {
      const data = await apiJson(`/api/projects/${encodeURIComponent(state.currentProject.id)}/categories`);
      applyCategoriesData(data.categories || [], resetSelection);
    } catch {
      // ignore if project has no extracted sheets yet
    }
  }

  function renderCategories() {
    const card = $("category-filter-card");
    const row = $("category-chips-row");
    if (!card || !row) return;
    const visible = state.categories.filter((c) => c.total > 0);
    card.classList.toggle("hidden", visible.length === 0);
    if (!visible.length) return;

    row.innerHTML = visible
      .map((c) => {
        const checked = state.selectedCategories.includes(c.id);
        return `
          <label class="cat-chip ${checked ? "checked" : ""}">
            <input type="checkbox" data-cat-id="${escapeHtml(c.id)}" ${checked ? "checked" : ""}>
            <span><strong>${escapeHtml(c.label_ar)}</strong></span>
            <span class="cat-chip-count">${c.translated}/${c.total}</span>
          </label>
        `;
      })
      .join("");

    row.querySelectorAll("[data-cat-id]").forEach((inp) => {
      inp.addEventListener("change", () => {
        const cid = inp.dataset.catId;
        if (inp.checked) {
          if (!state.selectedCategories.includes(cid)) state.selectedCategories.push(cid);
        } else {
          state.selectedCategories = state.selectedCategories.filter((x) => x !== cid);
        }
        inp.closest(".cat-chip")?.classList.toggle("checked", inp.checked);
        if (state.currentSheet) {
          state.sheetOffset = 0;
          loadSheetEntries();
        }
      });
    });
  }

  async function clearUncheckedCategories() {
    if (!state.currentProject) return;
    const unchecked = state.categories
      .filter((c) => c.total > 0 && !state.selectedCategories.includes(c.id))
      .map((c) => c.id);
    if (!unchecked.length) {
      return showToast("لا توجد فئات غير محددة لمسح ترجمتها.", true);
    }
    const trCount = state.categories
      .filter((c) => unchecked.includes(c.id))
      .reduce((a, c) => a + c.translated, 0);
    if (!trCount) {
      return showToast("الفئات غير المحددة لا تحتوي أي ترجمة حالياً.");
    }
    if (!confirm(`هل تريد مسح ${trCount} ترجمة من الفئات غير المحددة لإعادتها للإنجليزية الأصلية؟`)) return;
    try {
      const data = await apiJson(`/api/projects/${encodeURIComponent(state.currentProject.id)}/categories/clear`, {
        method: "POST",
        body: JSON.stringify({ categories: unchecked }),
      });
      state.currentProject.sheet_summary = data.sheet_summary;
      renderSheetSummary(data.sheet_summary);
      applyCategoriesData(data.categories, false);
      if (state.currentSheet) loadSheetEntries();
      showToast(`تم مسح ${data.cleared} ترجمة من الفئات غير المحددة.`);
    } catch (err) {
      showToast(err.message, true);
    }
  }

  // ---- Fonts ----
  async function loadFonts() {
    const data = await apiJson("/api/fonts");
    state.fonts = data.fonts || [];
    if (!state.selectedFontId || !state.fonts.some((f) => f.id === state.selectedFontId)) {
      const def = state.fonts.find((f) => f.is_default) || state.fonts[0];
      state.selectedFontId = def ? def.id : "";
    }
    if ($("set-font-id")) {
      $("set-font-id").innerHTML = state.fonts
        .map((f) => `<option value="${escapeHtml(f.id)}">${escapeHtml(f.name)} — ${f.is_ofl ? "OFL 1.1" : "نظام"}</option>`)
        .join("");
      $("set-font-id").value = state.selectedFontId;
    }
    renderFontsUI();
  }

  function renderFontsUI() {
    const grid = $("fonts-grid");
    if (!grid) return;
    const cur = state.fonts.find((f) => f.id === state.selectedFontId);
    if (cur && $("font-license-pill")) {
      $("font-license-pill").textContent = cur.license;
      $("font-license-pill").className = `pill ${cur.is_ofl ? "tier-very_easy" : "tier-medium"}`;
    }
    grid.innerHTML = state.fonts
      .map(
        (f) => `
        <button type="button" class="font-card ${f.id === state.selectedFontId ? "selected" : ""}" data-pick-font="${escapeHtml(f.id)}">
          <div class="font-card-title" dir="ltr">${escapeHtml(f.name)}</div>
          <div class="badge-row">
            <span class="badge ${f.is_ofl ? "tier-very_easy" : "tier-medium"}">${f.is_ofl ? "OFL 1.1" : "خط نظام"}</span>
            <span class="badge" dir="ltr">${formatBytes(f.size_bytes)}</span>
          </div>
        </button>
      `
      )
      .join("");
    grid.querySelectorAll("[data-pick-font]").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.selectedFontId = btn.dataset.pickFont;
        renderFontsUI();
        previewFont();
      });
    });
    const isSdf = $("sel-preview-mode")?.value === "sdf";
    $("wrap-render-size")?.classList.toggle("hidden", !isSdf);
    $("wrap-bold-dilate")?.classList.toggle("hidden", !isSdf);
  }

  async function uploadFontFile(file) {
    if (!file) return;
    try {
      const buf = await file.arrayBuffer();
      const res = await fetch("/api/fonts/upload", {
        method: "POST",
        headers: { "X-Filename": encodeURIComponent(file.name) },
        body: buf,
      });
      const data = await res.json();
      if (!res.ok) throw new Error(data.error || "فشل رفع الخط");
      state.fonts = data.fonts || [];
      state.selectedFontId = data.font.id;
      renderFontsUI();
      showToast(`تم رفع الخط ${data.font.filename}.`);
      await previewFont();
    } catch (err) {
      showToast(err.message, true);
    }
  }

  async function previewFont() {
    if (!state.selectedFontId) return;
    const mode = $("sel-preview-mode").value;
    const btn = $("btn-preview-font");
    btn.disabled = true;
    btn.textContent = mode === "sdf" ? "جاري التوليد..." : "جاري المعاينة...";
    try {
      const sample = `أهلاً بك يا بطل في مملكة الألعاب!\nاذهب إلى Bone Bottom واحصل على {0} نقطة.`;
      const data = await apiJson("/api/fonts/preview", {
        method: "POST",
        body: JSON.stringify({
          font_id: state.selectedFontId,
          mode,
          text: sample,
          render_size: Number($("input-render-size").value || 90),
          bold_dilate: Number($("input-bold-dilate").value || 1.4),
          max_chars: 42,
          enable_shaping: true,
        }),
      });
      const img = $("img-font-preview");
      img.src = `data:image/png;base64,${data.preview_b64}`;
      img.classList.remove("hidden");
      $("font-preview-placeholder").classList.add("hidden");

      if (mode === "sdf" && data.atlas_b64) {
        $("img-atlas-preview").src = `data:image/png;base64,${data.atlas_b64}`;
        $("atlas-preview-box").classList.remove("hidden");
        $("font-preview-meta").textContent = `${data.glyph_count} محرف · ${data.packed_height}/${data.atlas_size}`;
      } else {
        $("atlas-preview-box").classList.add("hidden");
        $("font-preview-meta").textContent = data.font_name;
      }
    } catch (err) {
      showToast(err.message, true);
    } finally {
      btn.disabled = false;
      btn.textContent = "تحديث المعاينة";
    }
  }

  // ---- Apply & Restore ----
  async function runPatch() {
    if (!state.currentProject) return;
    const btn = $("btn-patch");
    btn.disabled = true;
    btn.textContent = "جاري التطبيق...";
    try {
      const data = await apiJson(`/api/projects/${encodeURIComponent(state.currentProject.id)}/patch`, {
        method: "POST",
        body: JSON.stringify({
          source_lang: $("sel-source-lang").value,
          target_lang: state.selectedTargetLang || $("sel-source-lang").value,
          create_new_lang: $("chk-create-new").checked,
          new_lang_code: $("input-new-code").value.trim(),
          enable_shaping: $("opt-shaping").checked,
          align_right: $("opt-align-right").checked,
          smoke_test: $("opt-smoke-test").checked,
          max_chars: Number($("opt-max-chars").value || 38),
          patch_font: $("opt-patch-font").checked,
          font_id: state.selectedFontId,
          font_render_size: Number($("input-render-size").value || 90),
          font_bold_dilate: Number($("input-bold-dilate").value || 1.4),
        }),
      });
      state.currentProject = data.project;
      updateBackupBadge(data.project);
      const pr = data.patch;
      const banner = $("patch-result");
      banner.className = "result-banner";
      banner.textContent = `تم تطبيق ${pr.patched_entries} بند في ${pr.patched_sheets} ملف (${(pr.modified_files || []).join(", ")}). ${pr.note_ar || ""}`;
      banner.classList.remove("hidden");
      showToast("تم تطبيق التعريب وحفظ نسخة احتياطية.");
    } catch (err) {
      showToast(err.message, true);
    } finally {
      btn.disabled = false;
      btn.textContent = "تطبيق التعريب الآن";
    }
  }

  async function runRestore() {
    if (!state.currentProject) return;
    if (!confirm("هل تريد استعادة ملفات اللعبة الأصلية؟")) return;
    try {
      const data = await apiJson(`/api/projects/${encodeURIComponent(state.currentProject.id)}/restore`, {
        method: "POST",
        body: "{}",
      });
      const r = data.restore;
      const banner = $("patch-result");
      banner.className = r.all_ok ? "result-banner" : "result-banner warn";
      banner.textContent = `تمت الاستعادة: ${r.restored.length} ملف مسترجع، ${r.removed.length} ملف مضاف أُزيل. مطابقة SHA-256: ${r.all_ok ? "سليمة 100%" : "تحقق يدوياً"}.`;
      banner.classList.remove("hidden");
      showToast("تمت استعادة النسخة الأصلية.");
    } catch (err) {
      showToast(err.message, true);
    }
  }

  async function previewRtl() {
    try {
      const data = await apiJson("/api/preview-arabic", {
        method: "POST",
        body: JSON.stringify({
          text: $("rtl-input").value,
          max_chars: Number($("opt-max-chars").value || 38),
          enable_shaping: $("opt-shaping").checked,
          align_right: $("opt-align-right").checked,
          line_break: "<br>",
        }),
      });
      $("rtl-output").textContent = data.output;
    } catch (err) {
      showToast(err.message, true);
    }
  }

  // ---- Init ----
  document.addEventListener("DOMContentLoaded", async () => {
    document.querySelectorAll(".nav-btn").forEach((b) => {
      b.addEventListener("click", () => switchTab(b.dataset.tab));
    });
    document.querySelectorAll("[data-jump]").forEach((b) => {
      b.addEventListener("click", () => switchTab(b.dataset.jump));
    });
    document.querySelectorAll(".step-tab").forEach((t) => {
      t.addEventListener("click", () => goToStep(Number(t.dataset.step)));
    });
    document.querySelectorAll("[data-step-go]").forEach((b) => {
      b.addEventListener("click", () => goToStep(Number(b.dataset.stepGo)));
    });

    $("btn-discover").addEventListener("click", discoverGames);
    $("btn-browse").addEventListener("click", async () => {
      try {
        const d = await apiJson("/api/browse-folder", { method: "POST", body: "{}" });
        if (d.path) $("manual-path").value = d.path;
      } catch (err) {
        showToast(err.message, true);
      }
    });
    $("btn-scan-manual").addEventListener("click", () => {
      const p = $("manual-path").value.trim();
      if (!p) return showToast("أدخل مسار مجلد اللعبة أولاً.", true);
      scanAndOpen(p);
    });
    $("btn-rescan").addEventListener("click", () => {
      if (state.currentProject) {
        scanAndOpen(state.currentProject.game_path, state.currentProject.game_name, state.currentProject.scan?.store || "Manual");
      }
    });

    $("chk-create-new").addEventListener("change", syncNewLangUI);
    $("btn-extract").addEventListener("click", extractTexts);

    document.querySelectorAll(".mode-btn").forEach((b) => {
      b.addEventListener("click", () => switchTranslateMode(b.dataset.tmode));
    });
    document.querySelectorAll("[data-export]").forEach((b) => {
      b.addEventListener("click", () => exportFormat(b.dataset.export));
    });
    $("btn-export-chunks").addEventListener("click", () =>
      exportFormat("chunked_zip", {
        chunk_size: Number($("input-chunk-size").value || 100),
        only_untranslated: $("chk-chunk-untranslated").checked,
        glossary: $("ai-glossary").value,
      })
    );

    $("sel-active-provider").addEventListener("change", () => {
      state.activeProviderId = $("sel-active-provider").value;
      const cur = state.providers.find((p) => p.id === state.activeProviderId);
      if (cur && $("ai-active-model")) $("ai-active-model").value = cur.model || "";
    });
    $("btn-new-provider").addEventListener("click", () => applyProviderTemplate("lmstudio"));
    $("btn-save-provider").addEventListener("click", saveProvider);
    $("btn-delete-provider").addEventListener("click", () => deleteProvider());
    $("btn-save-settings").addEventListener("click", () => saveSettings());
    $("btn-discover-models").addEventListener("click", discoverProviderModels);
    $("input-model-search").addEventListener("input", renderDiscoveredModels);
    $("sel-discovered-models").addEventListener("change", () => {
      if ($("sel-discovered-models").value) $("prov-model").value = $("sel-discovered-models").value;
    });
    $("btn-ai-start").addEventListener("click", startAiTranslation);
    $("btn-ai-pause").addEventListener("click", () => controlAiTranslation("pause"));
    $("btn-ai-stop").addEventListener("click", () => controlAiTranslation("stop"));
    $("btn-agent-start").addEventListener("click", () => startAgent("untranslated"));
    $("btn-agent-discover").addEventListener("click", runAgentDiscovery);
    $("btn-agent-fix-defects").addEventListener("click", () => startAgent("defective_only"));
    $("btn-agent-scan-defects").addEventListener("click", scanAgentDefects);
    $("btn-agent-pause").addEventListener("click", () => controlAgent("pause"));
    $("btn-agent-stop").addEventListener("click", () => controlAgent("stop"));
    if ($("btn-agent-clear-questions")) {
      $("btn-agent-clear-questions").addEventListener("click", clearAllAgentQuestions);
    }
    $("agent-style-preset").addEventListener("change", () => {
      if ($("ai-style-preset")) $("ai-style-preset").value = $("agent-style-preset").value;
      if ($("agent-inspector-details")?.open) loadAgentInspector();
    });
    if ($("agent-inspector-details")) {
      $("agent-inspector-details").addEventListener("toggle", () => {
        if ($("agent-inspector-details").open) loadAgentInspector();
      });
    }
    $("ai-style-preset").addEventListener("change", () => {
      if ($("agent-style-preset")) $("agent-style-preset").value = $("ai-style-preset").value;
    });
    $("btn-cat-dialogue-only").addEventListener("click", () => {
      state.selectedCategories = ["dialogue"];
      renderCategories();
      if (state.currentSheet) { state.sheetOffset = 0; loadSheetEntries(); }
    });
    $("btn-cat-all").addEventListener("click", () => {
      state.selectedCategories = state.categories.filter((c) => c.total > 0).map((c) => c.id);
      renderCategories();
      if (state.currentSheet) { state.sheetOffset = 0; loadSheetEntries(); }
    });
    $("btn-clear-unchecked-cats").addEventListener("click", clearUncheckedCategories);

    const drop = $("import-drop");
    const fileInput = $("import-file");
    $("btn-choose-import").addEventListener("click", () => fileInput.click());
    fileInput.addEventListener("change", () => {
      if (fileInput.files && fileInput.files[0]) importFile(fileInput.files[0]);
      fileInput.value = "";
    });
    drop.addEventListener("dragover", (e) => { e.preventDefault(); drop.classList.add("dragover"); });
    drop.addEventListener("dragleave", () => drop.classList.remove("dragover"));
    drop.addEventListener("drop", (e) => {
      e.preventDefault();
      drop.classList.remove("dragover");
      const file = e.dataTransfer?.files?.[0];
      if (file) importFile(file);
    });

    $("btn-validate").addEventListener("click", runValidate);
    $("entry-search").addEventListener("input", () => {
      clearTimeout(state.searchTimer);
      state.searchTimer = setTimeout(() => { state.sheetOffset = 0; loadSheetEntries(); }, 240);
    });
    $("entry-filter-mode").addEventListener("change", () => { state.sheetOffset = 0; loadSheetEntries(); });
    $("btn-prev-page").addEventListener("click", () => { state.sheetOffset = Math.max(0, state.sheetOffset - state.sheetLimit); loadSheetEntries(); });
    $("btn-next-page").addEventListener("click", () => { state.sheetOffset += state.sheetLimit; loadSheetEntries(); });

    const fontInput = $("font-upload-input");
    $("btn-upload-font").addEventListener("click", () => fontInput.click());
    fontInput.addEventListener("change", () => {
      if (fontInput.files && fontInput.files[0]) uploadFontFile(fontInput.files[0]);
      fontInput.value = "";
    });
    $("sel-preview-mode").addEventListener("change", () => { renderFontsUI(); previewFont(); });
    $("btn-preview-font").addEventListener("click", previewFont);

    $("btn-patch").addEventListener("click", runPatch);
    $("btn-restore").addEventListener("click", runRestore);
    $("btn-rtl-preview").addEventListener("click", previewRtl);

    try {
      await loadEngines();
      await loadFonts();
      await loadProviders();
      await loadSettings();
      await loadProjects();
      await discoverGames();
    } catch (err) {
      showToast(err.message, true);
    }
  });
})();
