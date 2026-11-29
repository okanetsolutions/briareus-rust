//! Port of app/crash.c: unhandled-exception reports and a minidump under %LOCALAPPDATA%\Okanet\Briareus\Crashes,
//! written with dbghelp from a fresh thread. `crash_init` installs the filter first thing in `app::run`.
