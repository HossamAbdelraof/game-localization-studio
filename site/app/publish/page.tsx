import { PublishConsole } from "@/components/PublishConsole";
import { getCatalogHealth } from "@/lib/catalog-store";
import { MAX_ARCHIVE_BYTES } from "@/lib/i18n";

export const dynamic = "force-dynamic";

export default async function PublishPage() {
  let health = {
    ok: true,
    mode: "demo" as "postgres" | "demo",
    publish_enabled: false,
    max_archive_bytes: MAX_ARCHIVE_BYTES,
  };

  try {
    health = await getCatalogHealth();
  } catch {
    health = {
      ok: false,
      mode: "demo",
      publish_enabled: false,
      max_archive_bytes: MAX_ARCHIVE_BYTES,
    };
  }

  return (
    <PublishConsole
      mode={health.mode}
      publishEnabled={health.publish_enabled}
      maxArchiveBytes={health.max_archive_bytes}
    />
  );
}
