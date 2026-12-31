import {
  LibraryExplorer,
  type LibraryInitialFilters,
} from "@/components/LibraryExplorer";
import { listLibraryPacks } from "@/lib/catalog-store";

export const dynamic = "force-dynamic";

function firstString(value: string | string[] | undefined): string {
  if (Array.isArray(value)) return value[0] ?? "";
  return value ?? "";
}

const ALLOWED_SORTS = new Set<LibraryInitialFilters["sort"]>([
  "updated",
  "downloads",
  "title",
  "newest",
]);

export default async function LibraryPage({
  searchParams,
}: {
  searchParams: Promise<Record<string, string | string[] | undefined>>;
}) {
  const sp = await searchParams;
  const q = firstString(sp.q).trim();
  const engine = firstString(sp.engine).trim();
  const locale = firstString(sp.locale).trim();
  const dialect = firstString(sp.dialect).trim();
  const rawSort = firstString(sp.sort).trim() as LibraryInitialFilters["sort"];
  const sort: LibraryInitialFilters["sort"] = ALLOWED_SORTS.has(rawSort)
    ? rawSort
    : "updated";
  const parsedPage = Number.parseInt(firstString(sp.page), 10);
  const page = Number.isFinite(parsedPage) && parsedPage >= 1 ? parsedPage : 1;

  const initialData = await listLibraryPacks({
    q,
    engine,
    locale,
    dialect,
    sort,
    page,
    limit: 24,
  });

  return (
    <LibraryExplorer
      initialData={initialData}
      initialFilters={{ q, engine, locale, dialect, sort, page }}
    />
  );
}
