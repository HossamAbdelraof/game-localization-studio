import { NextRequest, NextResponse } from "next/server";
import { MAX_WIKI_QUERY_LENGTH, resolveWikiAvatar } from "@/lib/wiki-avatar";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function GET(request: NextRequest) {
  const rawGame = (request.nextUrl.searchParams.get("game") ?? "").trim();
  const rawCharacter = (request.nextUrl.searchParams.get("character") ?? "").trim();

  if (!rawCharacter) {
    return NextResponse.json(
      { error: "Missing required character parameter" },
      { status: 400 },
    );
  }
  if (rawCharacter.length > MAX_WIKI_QUERY_LENGTH || rawGame.length > MAX_WIKI_QUERY_LENGTH) {
    return NextResponse.json(
      { error: `Parameters must be at most ${MAX_WIKI_QUERY_LENGTH} characters` },
      { status: 400 },
    );
  }

  const result = await resolveWikiAvatar(rawGame, rawCharacter);
  return NextResponse.json(result, {
    status: 200,
    headers: {
      "Cache-Control": "public, max-age=3600, s-maxage=86400",
    },
  });
}
