import { NextRequest, NextResponse } from "next/server";
import { sanitizeWikiAvatarUrl } from "@/lib/pack-validator";
import {
  MAX_WIKI_IMAGE_BYTES,
  WIKI_IMAGE_ACCEPT,
  WIKI_IMAGE_TIMEOUT_MS,
  WIKI_USER_AGENT,
  normalizeAllowedImageMime,
} from "@/lib/wiki-avatar";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const MAX_REDIRECTS = 3;

async function fetchTrustedImage(initialUrl: string): Promise<Response | NextResponse> {
  let currentUrl = initialUrl;
  const deadline = Date.now() + WIKI_IMAGE_TIMEOUT_MS;

  for (let hop = 0; hop <= MAX_REDIRECTS; hop++) {
    const remainingMs = deadline - Date.now();
    if (remainingMs <= 0) {
      return NextResponse.json({ error: "Upstream image request timed out" }, { status: 504 });
    }

    let upstream: Response;
    try {
      upstream = await fetch(currentUrl, {
        method: "GET",
        redirect: "manual",
        signal: AbortSignal.timeout(remainingMs),
        headers: {
          "User-Agent": WIKI_USER_AGENT,
          Accept: WIKI_IMAGE_ACCEPT,
        },
      });
    } catch {
      return NextResponse.json({ error: "Failed to fetch wiki image" }, { status: 502 });
    }

    if (upstream.status >= 300 && upstream.status < 400) {
      const location = upstream.headers.get("location");
      if (!location || hop === MAX_REDIRECTS) {
        return NextResponse.json({ error: "Invalid redirect from image host" }, { status: 400 });
      }
      let nextCandidate: string;
      try {
        nextCandidate = new URL(location, currentUrl).toString();
      } catch {
        return NextResponse.json({ error: "Invalid redirect URL" }, { status: 400 });
      }
      const validatedNext = sanitizeWikiAvatarUrl(nextCandidate);
      if (!validatedNext) {
        return NextResponse.json({ error: "Redirect target host is not allowed" }, { status: 400 });
      }
      currentUrl = validatedNext;
      continue;
    }

    return upstream;
  }

  return NextResponse.json({ error: "Too many redirects" }, { status: 502 });
}

async function readBodyWithLimit(
  response: Response,
  maxBytes: number,
): Promise<{ ok: true; data: Uint8Array } | { ok: false; status: number; error: string }> {
  const contentLengthHeader = response.headers.get("content-length");
  if (contentLengthHeader) {
    const declaredLength = Number(contentLengthHeader);
    if (Number.isFinite(declaredLength) && declaredLength > maxBytes) {
      await response.body?.cancel().catch(() => {});
      return { ok: false, status: 413, error: "Image exceeds 2 MB limit" };
    }
  }

  if (!response.body) {
    return { ok: false, status: 502, error: "Upstream image response was empty" };
  }

  const reader = response.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;

  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (!value || value.byteLength === 0) continue;
      total += value.byteLength;
      if (total > maxBytes) {
        await reader.cancel().catch(() => {});
        return { ok: false, status: 413, error: "Image exceeds 2 MB limit" };
      }
      chunks.push(value);
    }
  } catch {
    return { ok: false, status: 502, error: "Failed while reading image stream" };
  }

  if (total === 0) {
    return { ok: false, status: 502, error: "Upstream image was empty" };
  }

  const merged = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    merged.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return { ok: true, data: merged };
}

export async function GET(request: NextRequest) {
  const rawUrl = request.nextUrl.searchParams.get("url");
  const validatedUrl = sanitizeWikiAvatarUrl(rawUrl);
  if (!validatedUrl) {
    return NextResponse.json(
      { error: "Invalid or disallowed wiki image URL" },
      { status: 400 },
    );
  }

  const upstreamOrError = await fetchTrustedImage(validatedUrl);
  if (upstreamOrError instanceof NextResponse) {
    return upstreamOrError;
  }
  const upstream = upstreamOrError;

  if (!upstream.ok) {
    await upstream.body?.cancel().catch(() => {});
    const status = upstream.status === 404 ? 404 : 502;
    return NextResponse.json({ error: "Upstream wiki image unavailable" }, { status });
  }

  const mime = normalizeAllowedImageMime(upstream.headers.get("content-type"));
  if (!mime) {
    await upstream.body?.cancel().catch(() => {});
    return NextResponse.json(
      { error: "Upstream resource is not an allowed raster image type" },
      { status: 415 },
    );
  }

  const bodyResult = await readBodyWithLimit(upstream, MAX_WIKI_IMAGE_BYTES);
  if (!bodyResult.ok) {
    return NextResponse.json({ error: bodyResult.error }, { status: bodyResult.status });
  }

  return new NextResponse(Buffer.from(bodyResult.data), {
    status: 200,
    headers: {
      "Content-Type": mime,
      "Content-Length": String(bodyResult.data.byteLength),
      "Cache-Control": "public, max-age=86400, s-maxage=86400, stale-while-revalidate=604800",
      "X-Content-Type-Options": "nosniff",
    },
  });
}
