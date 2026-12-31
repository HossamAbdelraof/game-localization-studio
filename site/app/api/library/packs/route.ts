import { NextResponse } from "next/server";
import { listLibraryPacks } from "@/lib/catalog-store";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const ALLOWED_SORTS = new Set(["updated", "downloads", "title", "newest"]);

export async function GET(request: Request) {
  try {
    const url = new URL(request.url);
    const q = url.searchParams.get("q") ?? undefined;
    const locale = url.searchParams.get("locale") ?? undefined;
    const dialect = url.searchParams.get("dialect") ?? undefined;
    const engine = url.searchParams.get("engine") ?? undefined;
    const rawSort = url.searchParams.get("sort") ?? "updated";
    const sort = (ALLOWED_SORTS.has(rawSort) ? rawSort : "updated") as
      | "updated"
      | "downloads"
      | "title"
      | "newest";

    const rawPage = Number(url.searchParams.get("page") ?? "1");
    const rawLimit = Number(url.searchParams.get("limit") ?? "24");
    const page = Number.isFinite(rawPage) && rawPage >= 1 ? Math.floor(rawPage) : 1;
    const limit =
      Number.isFinite(rawLimit) && rawLimit >= 1 ? Math.min(100, Math.floor(rawLimit)) : 24;

    const data = await listLibraryPacks({ q, locale, dialect, engine, sort, page, limit });
    return NextResponse.json(data, {
      status: 200,
      headers: { "Cache-Control": "no-store" },
    });
  } catch (err) {
    console.error("GET /api/library/packs error:", err);
    return NextResponse.json({ error: "catalog database error" }, { status: 500 });
  }
}
