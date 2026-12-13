//! JNI boundary used only by the isolated Android worker. No raw native pointers
//! are passed to Java; a null return means failure, not approval.
use jni::{objects::{JByteArray, JClass}, sys::{jbyteArray, jint}, JNIEnv};
use plugin_analyzer::{analyze_as, Engine, MAX_BYTES};
use std::{panic::{catch_unwind, AssertUnwindSafe}, ptr};

#[no_mangle]
pub extern "system" fn Java_ua_lezneve_pluginguard_NativeAnalyzer_analyze(
    env: JNIEnv<'_>, _class: JClass<'_>, input: JByteArray<'_>, engine: jint,
) -> jbyteArray {
    catch_unwind(AssertUnwindSafe(|| {
        let engine = match engine { 1 => Engine::Extera, 2 => Engine::Inu, _ => return None };
        let len = env.get_array_length(&input).ok()? as usize;
        if len == 0 || len > MAX_BYTES { return None; }
        let bytes = env.convert_byte_array(&input).ok()?;
        let report = analyze_as(Some(engine), &bytes);
        if !report.is_consistent() { return None; }
        let data = serde_json::to_vec(&report).ok()?;
        if data.len() > 16 * 1024 * 1024 { return None; }
        Some(env.byte_array_from_slice(&data).ok()?.into_raw())
    })).ok().flatten().unwrap_or(ptr::null_mut())
}
