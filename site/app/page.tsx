import { LandingClient } from "@/components/LandingClient";
import { getLibraryStats, listLibraryPacks } from "@/lib/catalog-store";
import { getLatestRelease } from "@/lib/releases";

export const dynamic = "force-dynamic";

export default async function HomePage() {
  const [stats, featured, release] = await Promise.all([
    getLibraryStats(),
    listLibraryPacks({ limit: 6, sort: "downloads" }),
    getLatestRelease(),
  ]);

  return (
    <LandingClient
      stats={stats}
      featuredPacks={featured.items}
      release={release}
      mode={stats.mode}
    />
  );
}
