//! Structured markers for internal proof budget exhaustion so callers never
//! have to match human-readable error strings to make control-flow decisions.
//! Display strings intentionally stay identical to the historical messages.

use std::fmt;

#[derive(Debug)]
pub(crate) struct MemoryBudgetExceeded(pub String);

impl fmt::Display for MemoryBudgetExceeded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MemoryBudgetExceeded {}

#[derive(Debug)]
pub(crate) struct AsyncAnalysisLimitExceeded(pub String);

impl fmt::Display for AsyncAnalysisLimitExceeded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "async_analysis_limit: {}", self.0)
    }
}

impl std::error::Error for AsyncAnalysisLimitExceeded {}

/// Produced by `flow::WorkList` when its step budget is exhausted. `Display`
/// remains `"<label>: work budget exceeded"`.
#[derive(Debug)]
pub(crate) struct WorkBudgetExceeded {
    pub label: &'static str,
}

impl fmt::Display for WorkBudgetExceeded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: work budget exceeded", self.label)
    }
}

impl std::error::Error for WorkBudgetExceeded {}

pub(crate) fn memory_budget(message: &str) -> anyhow::Error {
    anyhow::Error::new(MemoryBudgetExceeded(message.to_owned()))
}

pub(crate) fn is_memory_budget(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.downcast_ref::<MemoryBudgetExceeded>().is_some())
}

pub(crate) fn async_analysis_limit(detail: &str) -> anyhow::Error {
    anyhow::Error::new(AsyncAnalysisLimitExceeded(detail.to_owned()))
}

pub(crate) fn is_async_analysis_limit(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.downcast_ref::<AsyncAnalysisLimitExceeded>().is_some()
            || cause
                .downcast_ref::<WorkBudgetExceeded>()
                .is_some_and(|work| work.label == "async_analysis_limit")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    #[test]
    fn typed_budget_markers_survive_context_and_preserve_messages() {
        let memory = memory_budget("context_state_memory_budget")
            .context("context proof")
            .context("module scan");
        assert_eq!(
            format!("{memory:#}"),
            "module scan: context proof: context_state_memory_budget"
        );
        assert!(is_memory_budget(&memory));
        assert!(!is_async_analysis_limit(&memory));

        let async_direct = async_analysis_limit("instruction budget exceeded").context("normalize");
        assert_eq!(
            format!("{async_direct:#}"),
            "normalize: async_analysis_limit: instruction budget exceeded"
        );
        assert!(is_async_analysis_limit(&async_direct));

        let work = anyhow::Error::new(WorkBudgetExceeded {
            label: "async_analysis_limit",
        })
        .context("carrier copies");
        assert_eq!(
            format!("{work:#}"),
            "carrier copies: async_analysis_limit: work budget exceeded"
        );
        assert!(is_async_analysis_limit(&work));

        // Proof budget labels of unrelated analyses must not be misclassified.
        let other_work = anyhow::Error::new(WorkBudgetExceeded {
            label: "ir_dataflow_limit: liveness",
        });
        assert!(!is_async_analysis_limit(&other_work));
    }

    #[test]
    fn lookalike_strings_without_typed_marker_are_not_matched() {
        let plain = anyhow::anyhow!("context_state_memory_budget");
        assert!(!is_memory_budget(&plain));
        let plain_async = anyhow::anyhow!("async_analysis_limit: fake");
        assert!(!is_async_analysis_limit(&plain_async));
    }
}
