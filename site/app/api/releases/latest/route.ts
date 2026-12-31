import { NextResponse } from "next/server";
import { getLatestRelease } from "@/lib/releases";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function GET() {
  const release = await getLatestRelease();
  return NextResponse.json(release, {
    status: 200,
    headers: {
      "Cache-Control": "public, s-maxage=300, stale-while-revalidate=600",
    },
  });
}
