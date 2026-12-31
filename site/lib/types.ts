export interface PackSummary {
  pack_id: string;
  game_id: string;
  game_title: string;
  locale: string;
  title: string;
  latest_version: number;
  sha256: string;
  archive_bytes: number;
}

export interface PackFilePatch {
  original_sha256: string;
  result_sha256: string;
  result_size: number;
}

export interface PackFileEntry {
  path: string;
  sha256: string;
  size: number;
  patch?: PackFilePatch | null;
}

export interface DialogueSample {
  source?: string | null;
  translated: string;
  scene?: string | null;
}

export interface PackCharacterEntry {
  name: string;
  dialect?: string | null;
  group?: string | null;
  notes?: string | null;
  avatar_url?: string | null;
  dialogue_samples?: DialogueSample[];
}

export interface PackManifest {
  schema_version: number;
  game_id: string;
  game_title: string;
  locale: string;
  release: string;
  game_build?: string | null;
  dialect?: string | null;
  archive_sha256?: string;
  characters?: PackCharacterEntry[];
  files: PackFileEntry[];
}

export type WebPackItem = PackSummary & {
  engine: string;
  dialect: string | null;
  description: string;
  author_name: string | null;
  tags: string[];
  featured: boolean;
  download_count: number;
  release: string;
  game_build: string | null;
  file_count: number;
  patch_count: number;
  character_count: number;
  version_count: number;
  published_at: string;
  updated_at: string;
};

export interface VersionEntry {
  version: number;
  release: string;
  game_build: string | null;
  sha256: string;
  archive_bytes: number;
  file_count: number;
  download_count: number;
  published_at: string;
  download_url: string;
}

export interface LibraryListResponse {
  items: WebPackItem[];
  total: number;
  page: number;
  limit: number;
  facets: {
    locales: string[];
    dialects: string[];
    engines: string[];
  };
  mode: "postgres" | "demo";
}

export interface PackDetailResponse {
  pack: WebPackItem;
  manifest: PackManifest;
  versions: VersionEntry[];
  mode: "postgres" | "demo";
}

export interface LibraryStatsResponse {
  total_packs: number;
  total_games: number;
  total_versions: number;
  total_downloads: number;
  locales_count: number;
  engines: { engine: string; count: number }[];
  mode: "postgres" | "demo";
}

export interface ReleaseAsset {
  name: string;
  download_url: string;
  size: number | null;
  download_count: number | null;
  sha256: string | null;
}

export interface LatestReleaseInfo {
  tag_name: string;
  name: string;
  published_at: string | null;
  html_url: string;
  body: string;
  assets: {
    lab: ReleaseAsset;
    installer: ReleaseAsset;
    checksums: ReleaseAsset;
  };
  fallback: boolean;
}
