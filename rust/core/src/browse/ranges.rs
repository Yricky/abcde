use super::*;
use crate::isa::{Isa, OperandKind};
use std::collections::{HashSet, VecDeque};

#[derive(Debug, Clone, Serialize)]
pub struct TaggedRange {
    pub tag: String,
    pub range: ByteRange,
}
#[derive(Debug, Clone, Serialize)]
pub struct RangeNode {
    pub object: Reference,
    pub owner_method: Option<u32>,
    pub intrinsic: ByteRange,
    pub additional: Vec<TaggedRange>,
    pub references: Vec<Reference>,
}
#[derive(Debug, Clone, Serialize)]
pub struct RangeGraph {
    pub nodes: Vec<RangeNode>,
    /// Union length, so nested classes/fields/methods and shared references never
    /// double-count bytes. The root itself is included.
    pub unique_bytes: u64,
    pub merged_ranges: Vec<ByteRange>,
}
#[derive(Debug, Clone, Copy)]
pub struct RangeLimits {
    pub max_objects: usize,
    pub max_depth: usize,
}
impl Default for RangeLimits {
    fn default() -> Self {
        Self {
            max_objects: 100_000,
            max_depth: 128,
        }
    }
}
impl AbcBrowser {
    /// Traverse references with explicit count/depth limits and deduplication.
    /// Supply owner_method for a Code root so MSL operands resolve unambiguously.
    /// Limits and malformed references are errors, never a silently partial graph.
    pub fn ranges(
        &self,
        root: Reference,
        owner_method: Option<u32>,
        isa: &Isa,
        limits: RangeLimits,
    ) -> Result<RangeGraph> {
        ensure!(
            limits.max_objects > 0 && limits.max_objects <= MAX_ITEMS && limits.max_depth <= 1024,
            "invalid range traversal limits"
        );
        let mut queue = VecDeque::from([(root, owner_method, 0usize)]);
        let mut visited = HashSet::new();
        let mut nodes = Vec::new();
        let mut budget = Budget::new();
        visited.insert((root, owner_method));
        while let Some((object, owner, depth)) = queue.pop_front() {
            budget.items::<RangeNode>(1)?;
            let node = self.range_node(object, owner, isa)?;
            budget.items::<Reference>(node.references.len())?;
            for reference in &node.references {
                let next_owner = if reference.kind == ObjectKind::Code {
                    if object.kind == ObjectKind::Method {
                        Some(object.offset)
                    } else {
                        owner
                    }
                } else {
                    None
                };
                if visited.insert((*reference, next_owner)) {
                    ensure!(
                        depth < limits.max_depth,
                        "resource_limit: reference traversal depth exceeded"
                    );
                    ensure!(
                        visited.len() <= limits.max_objects,
                        "resource_limit: reference traversal object count exceeded"
                    );
                    budget.items::<(Reference, Option<u32>, usize)>(1)?;
                    queue.push_back((*reference, next_owner, depth + 1));
                }
            }
            nodes.push(node);
        }
        let mut ranges = Vec::new();
        for node in &nodes {
            ranges.push(node.intrinsic);
            ranges.extend(node.additional.iter().map(|r| r.range));
        }
        ranges.sort_unstable_by_key(|range| (range.start, range.end));
        let mut merged_ranges: Vec<ByteRange> = Vec::new();
        for range in ranges {
            if let Some(last) = merged_ranges
                .last_mut()
                .filter(|last| range.start <= last.end)
            {
                last.end = last.end.max(range.end);
            } else {
                merged_ranges.push(range);
            }
        }
        let unique_bytes = merged_ranges.iter().map(|r| u64::from(r.len())).sum();
        Ok(RangeGraph {
            nodes,
            unique_bytes,
            merged_ranges,
        })
    }
    fn range_node(
        &self,
        object: Reference,
        owner_method: Option<u32>,
        isa: &Isa,
    ) -> Result<RangeNode> {
        let mut references = Vec::new();
        let mut additional = Vec::new();
        let intrinsic = match object.kind {
            ObjectKind::Class => {
                let class = self.class(object.offset)?;
                references.extend(class.super_class);
                references.extend(class.tags.iter().filter_map(|t| t.reference));
                for index in class.tags.iter().flat_map(|t| &t.interfaces) {
                    references.extend(self.field_type(object.offset, *index)?.class);
                }
                for field in &class.fields {
                    references.push(Reference {
                        kind: ObjectKind::Field,
                        offset: field.range.start,
                    });
                }
                for method in &class.methods {
                    references.push(Reference {
                        kind: ObjectKind::Method,
                        offset: method.range.start,
                    });
                }
                for name in ["scopeNames", "moduleRecordIdx"] {
                    references.extend(self.record_metadata(&class, name)?);
                }
                class.range
            }
            ObjectKind::Field => {
                let field = self.field(object.offset)?;
                references.push(self.reference(ObjectKind::String, field.name_offset)?);
                references.extend(field.tags.iter().filter_map(|t| t.reference));
                references.extend(field.field_type.class);
                field.range
            }
            ObjectKind::Method => {
                let method = self.method(object.offset)?;
                references.push(self.reference(ObjectKind::String, method.name_offset)?);
                references.extend(method.tags.iter().filter_map(|t| t.reference));
                references.extend(method.prototype);
                method.range
            }
            ObjectKind::String => self.string(object.offset)?.range,
            ObjectKind::Prototype => self.prototype(object.offset)?.range,
            ObjectKind::Annotation => {
                let annotation = self.annotation(object.offset)?;
                references.extend(annotation.annotation_type.class);
                for element in annotation.elements {
                    references.push(self.reference(ObjectKind::String, element.name_offset)?);
                    references.extend(element.reference);
                }
                annotation.range
            }
            ObjectKind::ParameterAnnotations => {
                let annotations = self.parameter_annotations(object.offset)?;
                references.extend(annotations.parameters.into_iter().flatten());
                annotations.range
            }
            ObjectKind::Code => {
                let code = self.code(object.offset)?;
                let (_, instructions, _) = self.decode_checked(&code, isa, &mut Budget::new())?;
                for instruction in instructions {
                    for operand in instruction.operands {
                        let kind = match operand.kind {
                            OperandKind::StringId => ObjectKind::String,
                            OperandKind::LiteralId => ObjectKind::LiteralArray,
                            _ => continue,
                        };
                        let owner = owner_method.context(
                            "code range traversal requires owner method for MSL references",
                        )?;
                        references.push(self.reference(
                            kind,
                            self.resolve_msl(owner, u32::try_from(operand.value)?)?,
                        )?);
                    }
                }
                code.range
            }
            ObjectKind::DebugInfo => {
                let info = self.debug_info(object.offset)?;
                for off in &info.parameter_name_offsets {
                    if *off != 0 {
                        references.push(self.reference(ObjectKind::String, *off)?);
                    }
                }
                let state = self.line_number_program(&info)?;
                additional.push(TaggedRange {
                    tag: "line_number_program".to_owned(),
                    range: state.range,
                });
                for event in state.events {
                    match event.event {
                        DebugEventKind::StartLocal {
                            name_offset,
                            type_offset,
                            signature_offset,
                            ..
                        } => {
                            for off in [Some(name_offset), Some(type_offset), signature_offset]
                                .into_iter()
                                .flatten()
                                .filter(|o| *o != 0)
                            {
                                references.push(self.reference(ObjectKind::String, off)?);
                            }
                        }
                        DebugEventKind::SetFile { name_offset } => {
                            references.push(self.reference(ObjectKind::String, name_offset)?)
                        }
                        DebugEventKind::SetSourceCode { source_offset } => {
                            references.push(self.reference(ObjectKind::String, source_offset)?)
                        }
                        _ => {}
                    }
                }
                info.range
            }
            ObjectKind::LiteralArray => {
                let literals = self.literal_array(object.offset)?;
                for literal in &literals.values {
                    match literal.value {
                        LiteralValue::Reference { reference }
                            if reference.kind != ObjectKind::Method =>
                        {
                            references.push(reference)
                        }
                        LiteralValue::TypedArray { count, .. } if literal.tag == 0x15 => {
                            ensure!(
                                count as usize <= MAX_ITEMS,
                                "resource_limit: typed array reference count exceeded"
                            );
                            for value in self.typed_array_values(literal, 0, count)? {
                                references.push(
                                    self.reference(ObjectKind::String, value.raw_bits as u32)?,
                                );
                            }
                        }
                        _ => {}
                    }
                }
                literals.range
            }
            ObjectKind::Module => {
                let module = self.module(object.offset)?;
                for offset in module.module_request_offsets {
                    references.push(self.reference(ObjectKind::String, offset)?);
                }
                for entry in module.entries {
                    for offset in [
                        entry.local_name_offset,
                        entry.import_name_offset,
                        entry.export_name_offset,
                    ]
                    .into_iter()
                    .flatten()
                    {
                        references.push(self.reference(ObjectKind::String, offset)?);
                    }
                }
                module.range
            }
        };
        ensure!(
            references.len() <= MAX_ITEMS,
            "resource_limit: too many object references"
        );
        let mut seen = HashSet::new();
        references.retain(|reference| seen.insert(*reference));
        Ok(RangeNode {
            object,
            owner_method,
            intrinsic,
            additional,
            references,
        })
    }
}
