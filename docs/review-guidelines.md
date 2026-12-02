# Review guidelines

Read the source Issue, the PR description, and the diff at the current PR head.
Record the head commit SHA in the review. Check that the changes cover the
claimed scope and that each applicable mandatory pre-merge criterion has
evidence for that revision. Verify criteria directly when possible and check
that each reported result matches the expected result in the Issue.

## Report blocking findings

For each blocking finding, give the source Issue and affected requirement or
criterion, the reviewed head SHA, and the relevant location. Cite concrete
evidence, such as a failing command and its output or a file and line that shows
the problem. Explain how to verify the correction and what result to expect.
Review the updated head and rerun the affected checks after a fix.

## Wait for a meaningful change

If required CI is pending, wait for its result. If the Issue identifies a
genuine human dependency, record the required evidence or decision and why it is
needed. For blocked work, record the blocker and the concrete condition for
resuming in the Issue, PR, or ProjectWeave status. Examples include a result
from a named CI job on the current head, a new commit addressing a finding, or
receipt of the specified decision. Wait for that change before repeating review,
PR publication, or a merge attempt.

## Decide whether the PR is ready

For a complete PR, require evidence that all mandatory pre-merge checks pass.
For an intentionally partial PR, verify the included scope and confirm that the
remainder is recorded and the Issue stays open. Failed or unverified mandatory
checks for the included scope block merge. Follow the
[merge and closure rules](development-flow.md#review-and-merge).
Keep publication-only checks pending until they can run after merge and Issue
closure, as described in
[post-publication verification](development-flow.md#post-publication-verification).
