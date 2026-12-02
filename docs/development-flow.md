# Development flow

Start implementation from `main` and target `main` in pull requests. Use
English for repository guidance and templates, Issue and pull request titles and
bodies, reviews, and commit messages.

## Prepare the Issue

Use the [Issue template](../.github/ISSUE_TEMPLATE/change-request.md) to describe
the goal, deliverables, and scope boundaries. Apply the `task` label to Issues
intended for ProjectWeave execution.

Give each mandatory pre-merge criterion an identifier, a way to verify it, and
an expected result. An agent should be able to run the check or inspect the
evidence by default. Require human input before merge only when the Issue
explains why it is necessary and identifies the evidence or decision needed.
Record any checks that require publication under
[post-publication verification](#post-publication-verification).

## Implement and open a pull request

Read the source Issue and relevant files, then implement the scoped change on a
branch from `main`. Run the checks appropriate to the change and capture their
results. For documentation and templates, check links, anchors, template syntax,
and whitespace. Use concise commit messages that describe the change and
reference the Issue.

Use the [pull request template](../.github/pull_request_template.md) to record the
source Issue, the changes, evidence for each mandatory criterion, any remaining
scope, and any post-publication checks.

## Review and merge

Follow the [review guidelines](review-guidelines.md) to check the current PR head.
Merge into `main` once the applicable mandatory pre-merge checks pass and blocking
findings are resolved.

- **Complete work** uses `Closes #N` in the PR description once the PR satisfies
  the full Issue and all mandatory pre-merge checks pass. Confirm that GitHub
  closes the Issue after merge.
- **Intentionally partial work** uses `Related to #N` in the PR description and a
  non-closing Issue reference in commit messages. Describe what remains, verify
  the criteria that apply to the portion being merged, and leave the Issue open.

## Post-publication verification

When verification requires publication, list the steps and expected result in
the Issue and mark the check pending in the PR. Merge the otherwise complete PR
and confirm Issue closure on `main`. Once publication occurs, run the check and
record the actual result in the merged PR or closed Issue. Open a separate Issue
for any defect the check reveals and link back to the original Issue or PR.
