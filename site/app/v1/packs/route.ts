import { NextResponse } from "next/server";
import { isAuthorizedRequest } from "@/lib/auth";
import { listDesktopPacks, publishPack } from "@/lib/catalog-store";
import { hasDatabase } from "@/lib/db";
import { MAX_ARCHIVE_BYTES, PackValidationError } from "@/lib/pack-validator";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function GET(request: Request) {
  try {
    const url = new URL(request.url);
    const gameId = url.searchParams.get("game_id") ?? undefined;
    const locale = url.searchParams.get("locale") ?? undefined;
    const packs = await listDesktopPacks({ game_id: gameId, locale });
    return NextResponse.json(packs, {
      status: 200,
      headers: { "Cache-Control": "no-store" },
    });
  } catch (err) {
    console.error("GET /v1/packs error:", err);
    return NextResponse.json({ error: "catalog database error" }, { status: 500 });
  }
}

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

  const contentLengthHeader = request.headers.get("content-length");
  if (contentLengthHeader) {
    const declaredSize = Number(contentLengthHeader);
    if (Number.isFinite(declaredSize) && declaredSize > MAX_ARCHIVE_BYTES) {
      return NextResponse.json(
        { error: `archive exceeds maximum allowed size (${MAX_ARCHIVE_BYTES} bytes)` },
        { status: 413 },
      );
    }
  }

  try {
    const arrayBuffer = await request.arrayBuffer();
    if (arrayBuffer.byteLength > MAX_ARCHIVE_BYTES) {
      return NextResponse.json(
        { error: `archive exceeds maximum allowed size (${MAX_ARCHIVE_BYTES} bytes)` },
        { status: 413 },
      );
    }
    const zipBytes = Buffer.from(arrayBuffer);

    const engine = request.headers.get("x-pack-engine") ?? undefined;
    const description = request.headers.get("x-pack-description") ?? undefined;
    const authorName = request.headers.get("x-pack-author") ?? undefined;
    const rawTags = request.headers.get("x-pack-tags") ?? "";
    const tags = rawTags
      .split(",")
      .map((t) => t.trim())
      .filter(Boolean);

    const summary = await publishPack({
      zipBytes,
      engine,
      description,
      author_name: authorName,
      tags,
    });

    return NextResponse.json(summary, {
      status: 201,
      headers: { "Cache-Control": "no-store" },
    });
  } catch (err) {
    if (err instanceof PackValidationError) {
      return NextResponse.json({ error: err.message }, { status: err.status });
    }
    console.error("POST /v1/packs error:", err);
    return NextResponse.json({ error: "catalog database error" }, { status: 500 });
  }
}
