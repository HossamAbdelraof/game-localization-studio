import { NextResponse } from "next/server";
import { getLibraryPackDetail } from "@/lib/catalog-store";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function GET(
  _request: Request,
  context: { params: Promise<{ pack_id: string }> },
) {
  const { pack_id: packId } = await context.params;
  try {
    const detail = await getLibraryPackDetail(packId);
    if (!detail) {
      return NextResponse.json({ error: "pack not found" }, { status: 404 });
    }
    return NextResponse.json(detail, {
      status: 200,
      headers: { "Cache-Control": "no-store" },
    });
  } catch (err) {
    console.error("GET /api/library/packs/[pack_id] error:", err);
    return NextResponse.json({ error: "catalog database error" }, { status: 500 });
  }
}
