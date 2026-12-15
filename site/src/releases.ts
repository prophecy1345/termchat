// Release notes and articles, shared by the changelog page, the blog and the feed.
import { compiledContent } from "../../CHANGELOG.md";

export type Release = { version: string; html: string; date?: Date };
export type Post = {
  slug: string;
  lang: "en" | "ru";
  title: string;
  description: string;
  date: Date;
  html: string;
};

/** Publication dates from GitHub; without them (offline, rate limit) the notes still build. */
async function dates(): Promise<Record<string, Date>> {
  try {
    // Every page: past 100 releases the older ones lost their dates (audit 2026-12-12, finding 16).
    const list: { tag_name: string; published_at: string | null; draft: boolean }[] = [];
    for (let page = 1; page <= 20; page++) {
      const r = await fetch(`https://api.github.com/repos/prophecy1345/termchat.app/releases?per_page=100&page=${page}`);
      if (!r.ok) return {};
      const batch: typeof list = await r.json();
      list.push(...batch);
      if (batch.length < 100) break;
    }
    return Object.fromEntries(
      list.filter((x) => !x.draft && x.published_at).map((x) => [x.tag_name.replace(/^v/, ""), new Date(x.published_at!)]),
    );
  } catch {
    return {};
  }
}

let cached: Promise<Release[]> | undefined;

/** CHANGELOG.md split at its `## x.y.z` headings, newest first. */
export function releases(): Promise<Release[]> {
  cached ??= (async () => {
    const [html, when] = await Promise.all([compiledContent(), dates()]);
    const parts = html.split(/(?=<h2[^>]*>)/).slice(1);
    return parts.flatMap((part) => {
      const m = part.match(/^<h2[^>]*>([^<]+)<\/h2>/);
      if (!m) return [];
      const version = m[1].trim();
      if (!/^\d+\.\d+\.\d+$/.test(version)) return [];
      return [{ version, html: part.slice(m[0].length).trim(), date: when[version] }];
    });
  })();
  return cached;
}

const files = import.meta.glob<{
  frontmatter: { title: string; description: string; date: string; lang: "en" | "ru"; draft?: boolean };
  compiledContent: () => Promise<string>;
}>("./posts/*.md", { eager: true });

/** Articles in `src/posts`, newest first. A draft builds nowhere. */
export async function posts(lang?: "en" | "ru"): Promise<Post[]> {
  const all = await Promise.all(
    Object.entries(files).map(async ([file, m]) => ({
      slug: file.replace(/^.*\//, "").replace(/(\.ru)?\.md$/, ""),
      lang: m.frontmatter.lang,
      title: m.frontmatter.title,
      description: m.frontmatter.description,
      date: new Date(m.frontmatter.date),
      draft: m.frontmatter.draft === true,
      html: await m.compiledContent(),
    })),
  );
  // Nothing hides a future post: it goes live at once with a wrong date. Hold one back with `draft: true`.
  // `!(<=)` also catches an invalid date (NaN).
  const late = all.find((p) => !p.draft && !(p.date.getTime() <= Date.now() + 86_400_000));
  if (late) throw new Error(`post ${late.slug} (${late.lang}) has a future or invalid date`);
  return all
    .filter((p) => !p.draft && (!lang || p.lang === lang))
    .sort((a, b) => b.date.getTime() - a.date.getTime());
}

/** Entries per page of the blog and of the changelog. */
export const PER_PAGE = { blog: 10, changelog: 15 };

/** `/blog/` for page 1, `/blog/page/2/` after it. */
export const pagePath = (root: string, n: number) => (n <= 1 ? root : `${root}page/${n}/`);

/** Page numbers 2 and up, for `getStaticPaths`. */
export const morePages = (count: number, per: number) =>
  Array.from({ length: Math.max(0, Math.ceil(count / per) - 1) }, (_, i) => ({ params: { n: String(i + 2) } }));
