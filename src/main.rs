use std::process::ExitCode;

use trello_wrapper::query::{self, budget::BudgetAllocator};

/// Counts heap use so the query worker can enforce its memory limit.
#[global_allocator]
static ALLOCATOR: BudgetAllocator = BudgetAllocator;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().collect();
    if query::is_worker(&args) {
        return ExitCode::from(query::worker_main());
    }
    ExitCode::from(trello_wrapper::run(args).code())
}
