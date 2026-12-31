import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { PackDetailView } from "@/components/PackDetailView";
import { getLibraryPackDetail } from "@/lib/catalog-store";

export const dynamic = "force-dynamic";

export async function generateMetadata({
  params,
}: {
  params: Promise<{ pack_id: string }>;
}): Promise<Metadata> {
  const { pack_id } = await params;
  const detail = await getLibraryPackDetail(decodeURIComponent(pack_id));
  if (!detail) {
    return { title: "Pack not found | Game Translation Lab" };
  }
  return {
    title: `${detail.pack.game_title} (${detail.pack.locale}) | Game Translation Lab`,
    description:
      detail.pack.description ||
      `Arabic localization pack for ${detail.pack.game_title} (${detail.pack.engine}).`,
  };
}

export default async function PackDetailPage({
  params,
}: {
  params: Promise<{ pack_id: string }>;
}) {
  const { pack_id } = await params;
  const decodedId = decodeURIComponent(pack_id);
  const detail = await getLibraryPackDetail(decodedId);

  if (!detail) {
    notFound();
  }

  return <PackDetailView data={detail} />;
}
