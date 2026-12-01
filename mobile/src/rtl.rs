#[cfg(test)]
pub(crate) use farcaster_chat_ui::rtl::contains_rtl;
pub(crate) use farcaster_chat_ui::rtl::{
    anchor_rtl_line, is_rtl_paragraph, rtl_char_budget, wrap_rtl_lines,
};

#[cfg(test)]
#[path = "rtl_tests.rs"]
mod tests;
