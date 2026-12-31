import type { LatestReleaseInfo, ReleaseAsset } from "./types";

const DEFAULT_GITHUB_REPO = "HossamAbdelraof/game-localization-studio";

function getRepoSlug(): string {
  const configured = process.env.GITHUB_REPO?.trim();
  return configured && /^[A-Za-z0-9._-]+\/[A-Za-z0-9._-]+$/.test(configured)
    ? configured
    : DEFAULT_GITHUB_REPO;
}

function buildFallbackRelease(repo: string): LatestReleaseInfo {
  const baseDownload = `https://github.com/${repo}/releases/latest/download`;
  return {
    tag_name: "latest",
    name: "Latest build (c98e043)",
    published_at: "2026-12-28T21:33:45Z",
    html_url: `https://github.com/${repo}/releases/latest`,
    body: "Automated Windows x64 release builds of Game Translation Lab and Game Language Installer.",
    assets: {
      lab: {
        name: "game-translation-lab.exe",
        download_url: `${baseDownload}/game-translation-lab.exe`,
        size: 19_738_112,
        download_count: null,
        sha256: "e51735af9dfbfd61974adaf0ebd84c9d87208be4043c7bc8f241fd23360d841b",
      },
      installer: {
        name: "game-language-installer.exe",
        download_url: `${baseDownload}/game-language-installer.exe`,
        size: 10_742_272,
        download_count: null,
        sha256: "e248ba1608abc907030c3af45d8828dd50d60cac65695567e9a9a40e77696899",
      },
      checksums: {
        name: "SHA256SUMS.txt",
        download_url: `${baseDownload}/SHA256SUMS.txt`,
        size: 187,
        download_count: null,
        sha256: null,
      },
    },
    fallback: true,
  };
}

interface GitHubAsset {
  name?: string;
  browser_download_url?: string;
  size?: number;
  download_count?: number;
  digest?: string | null;
}

interface GitHubReleaseResponse {
  tag_name?: string;
  name?: string;
  published_at?: string | null;
  html_url?: string;
  body?: string | null;
  assets?: GitHubAsset[];
}

function parseSha256Sums(text: string): Map<string, string> {
  const map = new Map<string, string>();
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) continue;
    const match = line.match(/^([0-9a-fA-F]{64})\s+\*?(.+)$/);
    if (match) {
      map.set(match[2].trim(), match[1].toLowerCase());
    }
  }
  return map;
}

function normalizeDigest(digest: string | null | undefined): string | null {
  if (!digest) return null;
  const trimmed = digest.trim();
  const match = trimmed.match(/^sha256:([0-9a-fA-F]{64})$/i);
  return match ? match[1].toLowerCase() : null;
}

function mapAsset(
  name: string,
  fallbackAsset: ReleaseAsset,
  byName: Map<string, GitHubAsset>,
  sums: Map<string, string>,
): ReleaseAsset {
  const asset = byName.get(name);
  if (!asset) return fallbackAsset;
  const sha256 = sums.get(name) ?? normalizeDigest(asset.digest) ?? fallbackAsset.sha256;
  return {
    name,
    download_url: asset.browser_download_url || fallbackAsset.download_url,
    size: typeof asset.size === "number" ? asset.size : fallbackAsset.size,
    download_count: typeof asset.download_count === "number" ? asset.download_count : null,
    sha256,
  };
}

export async function getLatestRelease(): Promise<LatestReleaseInfo> {
  const repo = getRepoSlug();
  const fallback = buildFallbackRelease(repo);
  const headers: Record<string, string> = {
    Accept: "application/vnd.github+json",
    "User-Agent": "game-translation-lab-site",
  };
  const token = process.env.GITHUB_TOKEN?.trim();
  if (token) {
    headers.Authorization = `Bearer ${token}`;
  }

  try {
    const controller = new AbortController();
    const timeout = setTimeout(() => controller.abort(), 6000);
    const response = await fetch(`https://api.github.com/repos/${repo}/releases/latest`, {
      headers,
      signal: controller.signal,
      next: { revalidate: 300 },
    });
    clearTimeout(timeout);

    if (!response.ok) {
      return fallback;
    }

    const data = (await response.json()) as GitHubReleaseResponse;
    const assets = Array.isArray(data.assets) ? data.assets : [];
    const byName = new Map<string, GitHubAsset>();
    for (const asset of assets) {
      if (asset.name) {
        byName.set(asset.name, asset);
      }
    }

    const sums = new Map<string, string>();
    const checksumAsset = byName.get("SHA256SUMS.txt");
    if (checksumAsset?.browser_download_url) {
      try {
        const c2 = new AbortController();
        const t2 = setTimeout(() => c2.abort(), 4000);
        const sumRes = await fetch(checksumAsset.browser_download_url, {
          headers: { "User-Agent": "game-translation-lab-site" },
          signal: c2.signal,
          next: { revalidate: 300 },
        });
        clearTimeout(t2);
        if (sumRes.ok) {
          for (const [k, v] of parseSha256Sums(await sumRes.text())) {
            sums.set(k, v);
          }
        }
      } catch {
        // Checksum file fetch is best-effort; fallback digests remain intact.
      }
    }

    return {
      tag_name: data.tag_name || fallback.tag_name,
      name: data.name || data.tag_name || fallback.name,
      published_at: data.published_at ?? fallback.published_at,
      html_url: data.html_url || fallback.html_url,
      body: typeof data.body === "string" ? data.body : fallback.body,
      assets: {
        lab: mapAsset("game-translation-lab.exe", fallback.assets.lab, byName, sums),
        installer: mapAsset("game-language-installer.exe", fallback.assets.installer, byName, sums),
        checksums: mapAsset("SHA256SUMS.txt", fallback.assets.checksums, byName, sums),
      },
      fallback: false,
    };
  } catch {
    return fallback;
  }
}
