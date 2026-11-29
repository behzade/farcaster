#![cfg(any(target_os = "android", test))]
#![cfg_attr(not(target_os = "android"), allow(dead_code))]

mod app;
mod demo;
mod rtl;
mod views;

#[cfg(target_os = "android")]
mod platform;
