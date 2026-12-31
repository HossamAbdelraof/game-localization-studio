import { NextResponse } from "next/server";
import { getLibraryStats } from "@/lib/catalog-store";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function GET() {
  try {
    const stats = await getLibraryStats();
    return NextResponse.json(stats, {
      status: 200,
      headers: { "Cache-Control": "no-store" },
    });
  } catch (err) {
    console.error("GET /api/library/stats error:", err);
    return NextResponse.json({ error: "catalog database error" }, { status: 500 });
  }
}
