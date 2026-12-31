# Game Translation Lab — Web Portal & Catalog (`site/`)

تطبيق Next.js موحّد يجمع في نشر واحد على Vercel:
- الصفحة الرئيسية الثنائية اللغة (العربية RTL افتراضياً + الإنجليزية LTR) وروابط تنزيل آخر إصدار من GitHub Releases.
- مكتبة الترجمات القابلة للبحث والتصفية (`/library`) وصفحة تفاصيل كل حزمة (`/library/[pack_id]`) مع مراجعة تفاعلية لحوارات الشخصيات وشارة الفحص الأمني.
- **رفع ونشر الترجمات يتم حصرياً من خلال برنامج الاستديو (`Game Translation Lab`) بعد الفحص الأمني التلقائي** — لا توجد واجهة رفع عبر الويب.
- نفس واجهة الكتالوج المتوافقة مع برنامجي سطح المكتب:
  - `GET /v1/packs`
  - `POST /v1/packs` (مخصص لبرنامج الاستديو مع مصادقة Bearer Token وفحص أمني شامل ضد البرمجيات الخبيثة والحقن)
  - `GET /v1/packs/[pack_id]/versions/[version]/archive`

> إذا لم يُضبط `DATABASE_URL` يعمل الموقع تلقائياً في **وضع العرض التجريبي (Demo Mode)** بعرض نماذج تجريبية فقط حتى يتم ربط قاعدة بيانات Neon Postgres (`DATABASE_URL`)، وبعدها تظهر فقط الحزم الحقيقية المرفوعة من الاستديو.

---

## التشغيل المحلي | Local Development

```powershell
cd site
npm install
Copy-Item .env.example .env.local   # Optional: set DATABASE_URL & CATALOG_PUBLISH_TOKEN
npm run dev
```

افتح `http://127.0.0.1:3000`.

### الاختبارات والتحقق | Tests & Build

```powershell
npm test
npm run build
```

---

## متغيرات البيئة | Environment Variables

| Variable | Required | Description |
|---|---|---|
| `DATABASE_URL` (or `POSTGRES_URL`) | For production / publishing | PostgreSQL connection string (Neon, Supabase, or local Postgres). Schema `0001..0003` auto-migrates once on startup using an advisory lock. |
| `CATALOG_PUBLISH_TOKEN` | For Studio publishing | Secret Bearer token checked in constant time by `POST /v1/packs` (Studio-only publishing). |
| `GITHUB_TOKEN` | Optional | Raises GitHub API rate limit when fetching latest release info (`releases/latest`). |

---

## النشر على Vercel | Deploy on Vercel

1. Import `HossamAbdelraof/game-localization-studio` in Vercel.
2. Set **Root Directory** to `site`.
3. Add a PostgreSQL database:
   - **Recommended:** **Neon Postgres** from the Vercel Marketplace (automatically injects `DATABASE_URL` / `POSTGRES_URL`).
   - **Alternative:** **Supabase Postgres** (paste the pooled/direct Postgres connection string into `DATABASE_URL`).
4. Set **`CATALOG_PUBLISH_TOKEN`** in Vercel Project Settings → Environment Variables (generate a strong random secret and keep it private).
5. Deploy. Both the web portal and `/v1/packs` will be served from the same HTTPS origin: `https://<your-project>.vercel.app`.

---

## ربط تطبيقي سطح المكتب | Connect Desktop Apps

1. Go to GitHub → Repository **Settings → Secrets and variables → Actions → Variables**.
2. Create a variable named **`CATALOG_URL`** with your deployed origin (no trailing slash), e.g.:
   ```text
   https://<your-project>.vercel.app
   ```
3. The next push to `main` (`.github/workflows/release.yml`) bakes `CATALOG_URL` into both `game-translation-lab.exe` and `game-language-installer.exe`.
   - If `CATALOG_URL` is unset or empty, both apps safely default to `http://127.0.0.1:3000`.
4. Users can also paste the catalog URL manually in the Lab **Publish** page or the Installer **Database** bar, and enter the matching **`CATALOG_PUBLISH_TOKEN`** to publish packs from the Studio.

---

## توافق قاعدة البيانات | Schema Compatibility

`site/lib/schema.ts` mirrors `../migrations/`:
- `0001_translation_catalog.sql` (`games`, `translation_packs`, `pack_versions` with immutability trigger)
- `0002_pack_archives.sql` (`pack_archives` storing verified ZIP archives under the 4.4 MB Vercel body limit)
- `0003_web_library.sql` (additive metadata columns + `pack_version_stats` so `pack_versions` stays immutable)

The legacy Rust `crates/catalog-api` server remains compatible with the same database.
