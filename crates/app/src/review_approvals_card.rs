//! Port of app/review_approvals_card.c: the human approvals a pull request's risk asks for, as a card under its review
//! outcome. The Code reviews tab (screens::pulls) and Status (screens::status) draw it. TODO(pulls): port.
//!
//! CONTRACT for other families: `ApprovalForm` (Default), the `APPROVAL_*` constants, and the methods the port adds,
//! named after the C (`init`, `clear`, `writing`, `layout_begin`, `layout`, `action`, `place`, `finish`).

/// The card's actions, offset from the owner's `action_base`; Withdraw's argument is the approval's id.
pub const APPROVAL_ACT_APPROVE: i32 = 0;
pub const APPROVAL_ACT_WITHDRAW: i32 = 1;
pub const APPROVAL_ACT_SEND: i32 = 2;
pub const APPROVAL_ACT_CANCEL: i32 = 3;
pub const APPROVAL_ACT_RISK: i32 = 4;
pub const APPROVAL_ACTIONS: i32 = 5;
/// What `open` and `saving` hold for Approve; an approval's id stands for its withdrawal, 0 for nothing.
pub const APPROVAL_FORM_APPROVE: i64 = -1;

/// One pull request's card state (C `ApprovalForm`).
#[derive(Default)]
pub struct ApprovalForm {}

/// What a write's answer amounts to (C `ApprovalSent`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalSent {
    Landed,
    Failed,
    Stale,
}
