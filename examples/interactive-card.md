# Interactive review card (fixture IDs, no live network)

Text sample of the button layout rendered by
`telegram::interactive::review_keyboard`. Namespace, draft, and
candidate IDs are fixture values. The copy message itself stays plain
exact text with no buttons, so manual copying is unchanged; buttons
live on the final controls message.

## Controls message, current candidate (verdict pick) of 8

```text
Review 0123456789abcdef draft 2 revision 1 part 3/3
Human review checklist:
- ...
Copy SHA-256: <hash>
Characters: 148
Use the buttons below (Approve/Reject/Edit/Regenerate, plus candidate
navigation when alternates exist), or reply approve ...

[ Approve (Siap disalin) ] [ Reject (Tolak) ]
[ Edit (Revisi)          ] [ Regenerate     ]
[ ◀ Prev                 ] [ 1/8 · c1       ] [ Next ▶ ]
```

## After tapping Next twice: viewing alternate c3

The controls message is edited in place. Approve is replaced by
Promote while an alternate is on screen, so Approve can never be
mistaken as approving the viewed alternate.

```text
Review 0123456789abcdef draft 2 revision 1 part 1/1
Candidate 3/8 (c3) — alternate, viewing only — not promoted.
Category B; scores relevance 8 originality 8 personality 9 entertainment 8 context 8.
Current copy is candidate c1. Promote makes the viewed candidate the
new revision; Approve only appears on the current copy and asserts the
review checklist.

<rendered candidate c3 text>

[ Promote c3             ] [ Reject (Tolak) ]
[ Edit (Revisi)          ] [ Regenerate     ]
[ ◀ Prev                 ] [ 3/8 · c3       ] [ Next ▶ ]
```

## After Approve: final state, buttons removed

```text
Review 0123456789abcdef draft 2 revision 1 part 1/1
Ready: human checklist asserted. Manually copy the text yourself, then
reply shared.
(no buttons)
```

## Edit prompt (separate reply message)

```text
Edit draft 2 revision 1: send the full replacement text as your next
message (plain message, not a reply). It goes through the same
validation as the text edit command. /cancel or the button below
aborts. Prompt expires in 15 minutes.

[ Cancel ]
```

## Commands

```text
/status  controller, provider/readiness, counted-vs-cap budget,
         queue counts, next scheduled cycle (WIB)
/queue   drafts awaiting review with revision and age
/cycle   one manual research cycle, or the plain reason it is blocked
/cancel  abort a pending Edit/Reject prompt
```
