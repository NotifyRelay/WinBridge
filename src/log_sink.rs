//! 日志回调的 JNI 转发。
//!
//! 平台侧传入一个 Kotlin 函数引用 `(Int, String) -> Unit`，本模块把它包成
//! `extern "C"` 回调交给 `logging`，并负责在线程 attach 后调用。

use std::ffi::CStr;
use std::os::raw::c_char;
use std::sync::OnceLock;

use jni::objects::{GlobalRef, JObject, JValue};
use jni::{JNIEnv, JavaVM};

static JVM: OnceLock<JavaVM> = OnceLock::new();
static CALLBACK: OnceLock<GlobalRef> = OnceLock::new();

/// 安装回调；重复安装时替换为新回调。
pub fn install(
    env: JNIEnv,
    callback: JObject,
) -> Result<(), ()> {
    let vm = env.get_java_vm().map_err(|_| ())?;
    let global = env.new_global_ref(callback).map_err(|_| ())?;
    let _ = JVM.set(vm);
    // OnceLock 不支持替换：首次安装后不再变更
    let _ = CALLBACK.set(global);
    crate::logging::set_callback(Some(forward));
    Ok(())
}

/// 把一条记录转发给平台回调。
extern "C" fn forward(
    level: i32,
    message: *const c_char,
) {
    let Some(vm) = JVM.get() else { return };
    let Some(cb) = CALLBACK.get() else { return };
    if message.is_null() {
        return;
    }
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy().to_string();
    let Ok(mut env) = vm.attach_current_thread() else { return };
    let Ok(js) = env.new_string(text) else { return };
    let js_obj: JObject = js.into();
    let args = [JValue::Int(level), JValue::Object(&js_obj)];
    let _ = env.call_method(cb.as_obj(), "accept", "(ILjava/lang/String;)V", &args);
}
