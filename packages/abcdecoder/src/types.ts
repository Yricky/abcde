export type FileSession = {
  id: string;
  name: string;
  kind: "hap" | "abc" | "index";
  size: number;
  path: string;
};
export type Scope = { session: string; entry?: number };
export type Collection<T> = {
  items: T[];
  total: number;
};
export type Entry = {
  index: number;
  name: string;
  size: number;
  compressed_size: number;
  compression: number;
  is_directory: boolean;
};
export type ModuleBrief = {
  id: string;
  name: string;
  directory: string;
  method_count: number;
};
export type MethodBrief = {
  id: string;
  name: string;
  class_name: string;
  offset: number;
  kind: string;
  no_code: boolean;
};
export type SendableClass = {
  name: string;
  owner_method: number;
  instruction_offset: number;
  constructor: number;
  length: number;
  base_register: number;
  literal_offset: number;
  field_literal_offset: number;
  fields: { name: string; type_mask: number; is_static: boolean }[];
  members: {
    key: string;
    method: number;
    kind: string;
    length: number;
    is_static: boolean;
  }[];
};
export type ModuleDetail = ModuleBrief & {
  sendable_classes?: SendableClass[];
  sendable_diagnostics?: string[];
  source: string | null;
  simplified_source: string | null;
  simplification_diagnostic: string | null;
  source_format: "esm" | "arkts" | "commonjs" | null;
  source_extension: "mjs" | "ts" | "cjs" | null;
  source_validation: string | null;
  request_phases: ("eager" | "lazy")[] | null;
  phase_table_offset: number | null;
  import_bindings: {
    slot: number;
    local_name: string;
    import_name: string;
    module_request_index: number;
    module_request: string;
    namespace: boolean;
  }[] | null;
  diagnostic: string | null;
  imports: string[];
  exports: unknown;
  fields: unknown[];
  methods: MethodBrief[];
};
export type ImportCalls = Collection<{
  method: number;
  pc: number;
  opcode: string;
  kind: "Call" | "ExplicitReceiver" | "Construct";
  argument_count: number | null;
  import_index: number;
  path: (string | null)[];
  alternatives: number;
  cycle: boolean;
  truncated: boolean;
}> & {
  imports: {
    local: string;
    imported: string | null;
    source: string;
    phase: "Lazy" | "Eager";
    module_request_index: number;
  }[];
  /** True when the byte budget stopped scanning early; items and all counters below cover only the scanned prefix. */
  limited: boolean;
  /** Callsites with at least one import origin whose callee trace had a cycle. */
  cyclic: number;
  /** Callsites with at least one import origin whose callee trace was truncated. */
  truncated: number;
  /** Callsites with an import origin that could not produce a concrete import row (missing invocation PC or import slot). */
  unmapped: number;
};
export type MethodDetail = {
  simplified_source: string | null;
  simplification_diagnostic: string | null;
  method: MethodBrief;
  text: string;
  language: "javascript" | "typescript" | "plaintext" | "json";
  source_format: "esm" | "arkts" | null;
  source_extension: "js" | "ts" | null;
  source_validation: string | null;
  diagnostic: string | null;
  metadata: unknown;
};
export type HapDetail = {
  entry_count: number;
  config: unknown | null;
  profile: unknown | null;
  certificates: unknown[];
  sign_blocks: unknown | null;
  code_sign: "unimplemented";
};
export type AbcDetail = {
  version: number[];
  file_size: number;
  checksum: number;
  class_count: number;
  method_count: number;
  header: unknown;
};
export type Checksum = { stored: number; computed: number; matches: boolean };
export type SearchHit = { method: MethodBrief; text: string; pc?: number };
export type SearchResult = Collection<SearchHit> & {
  complete: boolean;
  skipped_references: number;
  skipped_methods: number;
  diagnostics: { method: MethodBrief; pc?: number; message: string }[];
};
export type ResourceBrief = {
  id: number;
  name: string;
  type: string;
  variant_count: number;
};
export type ResourceCollection = Collection<ResourceBrief> & {
  version: string;
  groups: string[];
  types: string[];
};
export type ResourceDetail = {
  id: number;
  name: string;
  type: string;
  variants: {
    qualifier: string;
    value: string;
    raw: number[];
    range: unknown;
    media: { status: string; path: string | null; entry: number | null } | null;
  }[];
};
export type ResourceMatrixRow = {
  id: number;
  name: string;
  variants: { qualifier: string; value: string; media_entry: number | null }[];
};
export type ResourceMatrix = Collection<ResourceMatrixRow> & {
  type: string;
  types: string[];
  counts: Record<string, number>;
  groups: string[];
};
export type Query = { query?: string };
export type Operations = {
  open: { args: { path: string }; result: FileSession };
  sessions: { args: Record<string, never>; result: FileSession[] };
  close: { args: { session: string }; result: null };
  hap: { args: Scope; result: HapDetail };
  entries: { args: Scope & Query; result: Collection<Entry> };
  abc: { args: Scope; result: AbcDetail };
  modules: { args: Scope & Query; result: Collection<ModuleBrief> };
  module: { args: Scope & { record: string }; result: ModuleDetail };
  module_calls: { args: Scope & { record: string }; result: ImportCalls };
  methods: {
    args: Scope & Query & { record?: string };
    result: Collection<MethodBrief>;
  };
  method: {
    args: Scope & { method: string; view: "asm" | "source" | "debug" };
    result: MethodDetail;
  };
  search: {
    args: Scope & {
      query: string;
      kind: "method" | "string";
      case_sensitive?: boolean;
    };
    result: SearchResult;
  };
  checksum: { args: Scope; result: Checksum };
  resources: {
    args: Scope & Query & { type?: string };
    result: ResourceCollection;
  };
  resource_matrix: {
    args: Scope & Query & { type?: string };
    result: ResourceMatrix;
  };
  resource: { args: Scope & { resource: number }; result: ResourceDetail };
};
