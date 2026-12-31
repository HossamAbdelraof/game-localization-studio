import { NextResponse } from "next/server";
import { getPackArchive } from "@/lib/catalog-store";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function GET(
  _request: Request,
  context: { params: Promise<{ pack_id: string; version: string }> },
) {
  const { pack_id: packId, version: rawVersion } = await context.params;
  if (!/^\d+$/.test(rawVersion)) {
    return NextResponse.json({ error: "version must be a positive integer" }, { status: 400 });
  }
  const version = Number(rawVersion);
  if (!Number.isSafeInteger(version) || version < 1) {
    return NextResponse.json({ error: "version must be a positive integer" }, { status: 400 });
  }

  try {
    const archive = await getPackArchive(packId, version);
    if (!archive) {
      return NextResponse.json({ error: "pack version not found" }, { status: 404 });
    }

    return new NextResponse(new Uint8Array(archive.bytes), {
      status: 200,
      headers: {
        "Content-Type": "application/zip",
        "Content-Length": String(archive.bytes.length),
        "Content-Disposition": `attachment; filename="${archive.filename}"`,
        ETag: `"${archive.sha256}"`,
        "Cache-Control": "no-store",
      },
    });
  } catch (err) {
    console.error("GET /v1/packs/.../archive error:", err);
    return NextResponse.json({ error: "catalog database error" }, { status: 500 });
  }
}
