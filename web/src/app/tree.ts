/**
 * Tree model shared by the module list and the HAP archive browser.
 *
 * The original Compose implementation (`TreeStruct` + `TreeModel`) builds a
 * hierarchical tree from slash separated paths, keeps folders collapsed by
 * default, expands every matching branch while filtering, and flattens the
 * visible nodes into a fixed-height list for a lazy/virtual list.
 */
export type TreeRow<T = unknown> = {
  key: string;
  depth: number;
  kind: "folder" | "leaf";
  segment: string;
  path: string;
  expanded: boolean;
  icon: string;
  value?: T;
  meta?: string;
};

type Leaf<T> = {
  type: "leaf";
  segment: string;
  path: string;
  key: string;
  value: T;
  meta?: string;
  icon?: string;
};

type Folder<T> = {
  type: "folder";
  segment: string;
  path: string;
  children: Node<T>[];
};

type Node<T> = Leaf<T> | Folder<T>;

export type TreeBuildOptions<T> = {
  pathOf: (value: T) => string;
  keyOf: (value: T) => string;
  metaOf?: (value: T) => string | undefined;
  iconOf?: (value: T) => string;
};

function folder<T>(segment: string, path: string): Folder<T> {
  return { type: "folder", segment, path, children: [] };
}

function sortChildren<T>(node: Folder<T>) {
  // Compose renders leaf children before folder children and sorts each group
  // by its path segment.
  node.children.sort((a, b) => {
    if (a.type !== b.type) return a.type === "leaf" ? -1 : 1;
    return a.segment.localeCompare(b.segment);
  });
  for (const child of node.children) {
    if (child.type === "folder") sortChildren(child);
  }
}

export function buildTree<T>(
  items: readonly T[],
  options: TreeBuildOptions<T>,
): Folder<T> {
  const root = folder<T>("", "");
  for (const item of items) {
    const path = options.pathOf(item);
    const segments = path.split("/").filter(Boolean);
    if (!segments.length) {
      root.children.push({
        type: "leaf",
        segment: path,
        path,
        key: `${path}#${options.keyOf(item)}`,
        value: item,
        meta: options.metaOf?.(item),
        icon: options.iconOf?.(item),
      });
      continue;
    }
    let node = root;
    segments.forEach((segment, index) => {
      const nextPath = node.path ? `${node.path}/${segment}` : segment;
      if (index === segments.length - 1) {
        node.children.push({
          type: "leaf",
          segment,
          path: nextPath,
          key: `${nextPath}#${options.keyOf(item)}`,
          value: item,
          meta: options.metaOf?.(item),
          icon: options.iconOf?.(item),
        });
      } else {
        let child = node.children.find(
          (candidate): candidate is Folder<T> =>
            candidate.type === "folder" && candidate.segment === segment,
        );
        if (!child) {
          child = folder<T>(segment, nextPath);
          node.children.push(child);
        }
        node = child;
      }
    });
  }
  sortChildren(root);
  return root;
}

function matchesSegment(segment: string, query: string) {
  return segment.includes(query);
}

function subtreeMatches<T>(node: Folder<T>, query: string): boolean {
  return node.children.some((child) =>
    child.type === "leaf"
      ? matchesSegment(child.segment, query)
      : matchesSegment(child.segment, query) || subtreeMatches(child, query),
  );
}

function flattenInto<T>(
  parent: Folder<T>,
  depth: number,
  expanded: ReadonlySet<string>,
  query: string,
  inheritedMatch: boolean,
  rows: TreeRow<T>[],
) {
  for (const child of parent.children) {
    if (child.type === "leaf") {
      if (!query || inheritedMatch || matchesSegment(child.segment, query)) {
        rows.push({
          key: child.key,
          depth,
          kind: "leaf",
          segment: child.segment,
          path: child.path,
          expanded: false,
          icon: child.icon ?? "class",
          value: child.value,
          meta: child.meta,
        });
      }
      continue;
    }
    if (!query) {
      const open = expanded.has(child.path);
      rows.push({
        key: `folder:${child.path}`,
        depth,
        kind: "folder",
        segment: child.segment,
        path: child.path,
        expanded: open,
        icon: "package",
      });
      if (open) flattenInto(child, depth + 1, expanded, query, false, rows);
      continue;
    }
    const selfMatch =
      inheritedMatch || matchesSegment(child.segment, query);
    if (!selfMatch && !subtreeMatches(child, query)) continue;
    // Compose expands the whole tree while filtering (`isFilterMode() || ...`).
    rows.push({
      key: `folder:${child.path}`,
      depth,
      kind: "folder",
      segment: child.segment,
      path: child.path,
      expanded: true,
      icon: "package",
    });
    flattenInto(child, depth + 1, expanded, query, selfMatch, rows);
  }
}

export function flattenTree<T>(
  root: Folder<T>,
  expanded: ReadonlySet<string>,
  query: string,
): TreeRow<T>[] {
  const rows: TreeRow<T>[] = [];
  flattenInto(root, 0, expanded, query.trim(), false, rows);
  return rows;
}

/**
 * Compose's `TreeModel.toggleExpand` expands the selected folder and all of its
 * ancestors. Collapsing only removes the selected folder, so deeper state is
 * preserved for a later expand.
 */
export function toggleExpanded(
  expanded: Set<string>,
  path: string,
  segments: string[],
) {
  if (expanded.has(path)) {
    expanded.delete(path);
    return;
  }
  let current = "";
  for (const segment of segments) {
    current = current ? `${current}/${segment}` : segment;
    expanded.add(current);
  }
}

function countAllLeaves<T>(node: Folder<T>): number {
  return node.children.reduce(
    (total, child) =>
      total + (child.type === "leaf" ? 1 : countAllLeaves(child)),
    0,
  );
}

function countMatching<T>(
  node: Folder<T>,
  query: string,
  inheritedMatch: boolean,
): number {
  let total = 0;
  for (const child of node.children) {
    if (child.type === "leaf") {
      if (inheritedMatch || !query || matchesSegment(child.segment, query))
        total++;
      continue;
    }
    const selfMatch =
      inheritedMatch || !query || matchesSegment(child.segment, query);
    if (query && !selfMatch && !subtreeMatches(child, query)) continue;
    total += selfMatch
      ? countAllLeaves(child)
      : countMatching(child, query, false);
  }
  return total;
}

/** Number of leaves shown by the current filter, independent of expansion. */
export function matchingLeafCount<T>(root: Folder<T>, query: string) {
  return countMatching(root, query.trim(), false);
}
