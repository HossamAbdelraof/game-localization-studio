import { NextResponse } from "next/server";
import { isAuthorizedRequest } from "@/lib/auth";
import { publishPack } from "@/lib/catalog-store";
import { hasDatabase } from "@/lib/db";
import { MAX_ARCHIVE_BYTES, PackValidationError } from "@/lib/pack-validator";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function POST(request: Request) {
  if (!isAuthorizedRequest(request)) {
    return NextResponse.json({ error: "invalid publish token" }, { status: 401 });
  }
  if (!hasDatabase()) {
    return NextResponse.json(
      { error: "DATABASE_URL is not configured; persistent publishing is disabled in demo mode" },
      { status: 503 },
    );
  }

  try {
    const formData = await request.formData();
    const file = formData.get("file");
    if (!(file instanceof File)) {
      return NextResponse.json({ error: "missing .zip file field" }, { status: 400 });
    }
    if (file.size === 0) {
      return NextResponse.json({ error: "uploaded file is empty" }, { status: 400 });
    }
    if (file.size > MAX_ARCHIVE_BYTES) {
      return NextResponse.json(
        { error: `archive exceeds maximum allowed size (${MAX_ARCHIVE_BYTES} bytes)` },
        { status: 413 },
      );
    }

    const zipBytes = Buffer.from(await file.arrayBuffer());
    const engine = String(formData.get("engine") ?? "").trim() || undefined;
    const description = String(formData.get("description") ?? "").trim() || undefined;
    const authorName = String(formData.get("author_name") ?? "").trim() || undefined;
    const rawTags = String(formData.get("tags") ?? "");
    const tags = rawTags
      .split(",")
      .map((t) => t.trim())
      .filter(Boolean);

    const pack = await publishPack({
      zipBytes,
      engine,
      description,
      author_name: authorName,
      tags,
    });

    return NextResponse.json(
      {
        pack,
        detail_url: `/library/${encodeURIComponent(pack.pack_id)}`,
      },
      {
        status: 201,
        headers: { "Cache-Control": "no-store" },
      },
    );
  } catch (err) {
    if (err instanceof PackValidationError) {
      return NextResponse.json({ error: err.message }, { status: err.status });
    }
    console.error("POST /api/library/publish error:", err);
    return NextResponse.json({ error: "catalog database error" }, { status: 500 });
  }
}
