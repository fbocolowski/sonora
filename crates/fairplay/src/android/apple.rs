//! The functions of Apple's Android libraries this crate calls, resolved once by their
//! mangled names. Signatures follow the SysV ABI: a C++ method takes `this` first, and a
//! by-value return of a C++ class goes through a hidden pointer before `this`.

use super::abi::{ErrorCode, SharedPtr, StdFunction, StdString, StdVector};
use super::loader::Android;
use std::ffi::{CStr, c_char, c_int, c_long, c_uint, c_ulong, c_void};

type P = *mut c_void;
type Str = *const StdString<'static>;
type Sp = *const SharedPtr;

/// `void (*)(long, shared_ptr<ProtocolDialog>, shared_ptr<...ResponseHandler>)`: the
/// shared pointers arrive by pointer (non-trivial by-value arguments).
pub type DialogHandler = unsafe extern "C" fn(i64, *mut SharedPtr, *mut SharedPtr);
/// `void (*)(shared_ptr<CredentialsRequest>, shared_ptr<...ResponseHandler>)`.
pub type CredentialsHandler = unsafe extern "C" fn(*mut SharedPtr, *mut SharedPtr);

macro_rules! apple {
    ($( $name:ident = $sym:literal : fn($($arg:ty),*) $(-> $ret:ty)?; )*) => {
        pub struct Apple {
            $( pub $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?, )*
            /// `__shared_ptr_emplace<T>` vtables, for objects built here.
            pub config_block: *const c_void,
            pub dialog_response_block: *const c_void,
            pub credentials_response_block: *const c_void,
            pub http_message_block: *const c_void,
        }

        impl Apple {
            pub fn resolve(android: &Android) -> Result<Apple, String> {
                Ok(Apple {
                    $(
                        // SAFETY: the symbol is the function named by its mangled name, whose
                        // parameters are the ones declared here.
                        $name: unsafe {
                            std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(
                                android.symbol(CStr::from_bytes_with_nul(concat!($sym, "\0").as_bytes()).expect("NUL-terminated"))?,
                            )
                        },
                    )*
                    config_block: android.symbol(c"_ZTVNSt6__ndk120__shared_ptr_emplaceIN17storeservicescore20RequestContextConfigENS_9allocatorIS2_EEEE")?,
                    dialog_response_block: android.symbol(c"_ZTVNSt6__ndk120__shared_ptr_emplaceIN17storeservicescore22ProtocolDialogResponseENS_9allocatorIS2_EEEE")?,
                    credentials_response_block: android.symbol(c"_ZTVNSt6__ndk120__shared_ptr_emplaceIN17storeservicescore19CredentialsResponseENS_9allocatorIS2_EEEE")?,
                    http_message_block: android.symbol(c"_ZTVNSt6__ndk120__shared_ptr_emplaceIN13mediaplatform11HTTPMessageENS_9allocatorIS2_EEEE")?,
                })
            }
        }
    };
}

apple! {
    // ── Device and request context ──────────────────────────────────────────
    foothill_config = "_ZN14FootHillConfig6configERKNSt6__ndk112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEE": fn(Str);
    device_guid_instance = "_ZN17storeservicescore10DeviceGUID8instanceEv": fn(*mut SharedPtr);
    device_guid_configure = "_ZN17storeservicescore10DeviceGUID9configureERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEES9_RKjRKb": fn(P, P, Str, Str, *const c_uint, *const u8);
    device_guid = "_ZN17storeservicescore10DeviceGUID4guidEv": fn(*mut SharedPtr, P);
    data_bytes = "_ZNK13mediaplatform4Data5bytesEv": fn(P) -> *const u8;
    data_length = "_ZNK13mediaplatform4Data6lengthEv": fn(P) -> usize;
    request_context_make_shared = "_ZNSt6__ndk110shared_ptrIN17storeservicescore14RequestContextEE11make_sharedIJRNS_12basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEEEEES3_DpOT_": fn(*mut SharedPtr, Str);
    config_new = "_ZN17storeservicescore20RequestContextConfigC2Ev": fn(P);
    config_base_directory = "_ZN17storeservicescore20RequestContextConfig20setBaseDirectoryPathERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(P, Str);
    config_client_identifier = "_ZN17storeservicescore20RequestContextConfig19setClientIdentifierERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(P, Str);
    config_version_identifier = "_ZN17storeservicescore20RequestContextConfig20setVersionIdentifierERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(P, Str);
    config_platform_identifier = "_ZN17storeservicescore20RequestContextConfig21setPlatformIdentifierERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(P, Str);
    config_product_version = "_ZN17storeservicescore20RequestContextConfig17setProductVersionERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(P, Str);
    config_device_model = "_ZN17storeservicescore20RequestContextConfig14setDeviceModelERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(P, Str);
    config_build_version = "_ZN17storeservicescore20RequestContextConfig15setBuildVersionERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(P, Str);
    config_locale_identifier = "_ZN17storeservicescore20RequestContextConfig19setLocaleIdentifierERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(P, Str);
    config_language_identifier = "_ZN17storeservicescore20RequestContextConfig21setLanguageIdentifierERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(P, Str);
    request_context_manager_configure = "_ZN21RequestContextManager9configureERKNSt6__ndk110shared_ptrIN17storeservicescore14RequestContextEEE": fn(Sp);
    request_context_init = "_ZN17storeservicescore14RequestContext4initERKNSt6__ndk110shared_ptrINS_20RequestContextConfigEEE": fn(P, P, Sp);
    request_context_fairplay_directory = "_ZN17storeservicescore14RequestContext24setFairPlayDirectoryPathERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(P, Str);
    request_context_storefront = "_ZNK17storeservicescore14RequestContext20storeFrontIdentifierERKNSt6__ndk110shared_ptrINS_6URLBagEEE": fn(*mut StdString<'static>, P, Sp);
    request_context_fairplay = "_ZN17storeservicescore14RequestContext8fairPlayEv": fn(*mut SharedPtr, P);
    fairplay_subscription_status = "_ZN17storeservicescore8FairPlay21getSubscriptionStatusEv": fn(P) -> StdVector;

    // ── Sign-in ─────────────────────────────────────────────────────────────
    presentation_make_shared = "_ZNSt6__ndk110shared_ptrIN20androidstoreservices28AndroidPresentationInterfaceEE11make_sharedIJEEES3_DpOT_": fn(*mut SharedPtr);
    presentation_dialog_handler = "_ZN20androidstoreservices28AndroidPresentationInterface16setDialogHandlerEPFvlNSt6__ndk110shared_ptrIN17storeservicescore14ProtocolDialogEEENS2_INS_36AndroidProtocolDialogResponseHandlerEEEE": fn(P, DialogHandler);
    presentation_credentials_handler = "_ZN20androidstoreservices28AndroidPresentationInterface21setCredentialsHandlerEPFvNSt6__ndk110shared_ptrIN17storeservicescore18CredentialsRequestEEENS2_INS_33AndroidCredentialsResponseHandlerEEEE": fn(P, CredentialsHandler);
    request_context_presentation = "_ZN17storeservicescore14RequestContext24setPresentationInterfaceERKNSt6__ndk110shared_ptrINS_21PresentationInterfaceEEE": fn(P, Sp);
    auth_flow_make_shared = "_ZNSt6__ndk110shared_ptrIN17storeservicescore16AuthenticateFlowEE11make_sharedIJRNS0_INS1_14RequestContextEEEEEES3_DpOT_": fn(*mut SharedPtr, Sp);
    auth_flow_run = "_ZN17storeservicescore16AuthenticateFlow3runEv": fn(P);
    auth_flow_response = "_ZNK17storeservicescore16AuthenticateFlow8responseEv": fn(P) -> Sp;
    auth_response_type = "_ZNK17storeservicescore20AuthenticateResponse12responseTypeEv": fn(P) -> c_int;
    auth_response_message = "_ZNK17storeservicescore20AuthenticateResponse15customerMessageEv": fn(P) -> Str;
    auth_response_error = "_ZNK17storeservicescore20AuthenticateResponse5errorEv": fn(P) -> Sp;
    error_code = "_ZNK17storeservicescore19StoreErrorCondition9errorCodeEv": fn(P) -> *const ErrorCode;
    error_what = "_ZNK17storeservicescore19StoreErrorCondition4whatEv": fn(P) -> *const c_char;
    dialog_title = "_ZNK17storeservicescore14ProtocolDialog5titleEv": fn(P) -> Str;
    dialog_message = "_ZNK17storeservicescore14ProtocolDialog7messageEv": fn(P) -> Str;
    dialog_buttons = "_ZNK17storeservicescore14ProtocolDialog7buttonsEv": fn(P) -> *const StdVector;
    button_title = "_ZNK17storeservicescore14ProtocolButton5titleEv": fn(P) -> Str;
    dialog_response_new = "_ZN17storeservicescore22ProtocolDialogResponseC1Ev": fn(P);
    dialog_response_select = "_ZN17storeservicescore22ProtocolDialogResponse17setSelectedButtonERKNSt6__ndk110shared_ptrINS_14ProtocolButtonEEE": fn(P, Sp);
    presentation_dialog_response = "_ZN20androidstoreservices28AndroidPresentationInterface28handleProtocolDialogResponseERKlRKNSt6__ndk110shared_ptrIN17storeservicescore22ProtocolDialogResponseEEE": fn(P, *const i64, Sp);
    credentials_title = "_ZNK17storeservicescore18CredentialsRequest5titleEv": fn(P) -> Str;
    credentials_message = "_ZNK17storeservicescore18CredentialsRequest7messageEv": fn(P) -> Str;
    credentials_need_code = "_ZNK17storeservicescore18CredentialsRequest28requiresHSA2VerificationCodeEv": fn(P) -> u8;
    credentials_response_new = "_ZN17storeservicescore19CredentialsResponseC1Ev": fn(P);
    credentials_response_user = "_ZN17storeservicescore19CredentialsResponse11setUserNameERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(P, Str);
    credentials_response_password = "_ZN17storeservicescore19CredentialsResponse11setPasswordERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(P, Str);
    credentials_response_type = "_ZN17storeservicescore19CredentialsResponse15setResponseTypeENS0_12ResponseTypeE": fn(P, c_int);
    presentation_credentials_response = "_ZN20androidstoreservices28AndroidPresentationInterface25handleCredentialsResponseERKNSt6__ndk110shared_ptrIN17storeservicescore19CredentialsResponseEEE": fn(P, Sp);

    // ── Account tokens ──────────────────────────────────────────────────────
    http_message_new = "_ZN13mediaplatform11HTTPMessageC2ENSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEES7_": fn(P, *mut StdString<'static>, *mut StdString<'static>);
    http_message_header = "_ZN13mediaplatform11HTTPMessage9setHeaderERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEES9_": fn(P, Str, Str);
    http_message_body = "_ZN13mediaplatform11HTTPMessage11setBodyDataEPcm": fn(P, *mut c_char, c_ulong);
    url_request_new = "_ZN17storeservicescore10URLRequestC2ERKNSt6__ndk110shared_ptrIN13mediaplatform11HTTPMessageEEERKNS2_INS_14RequestContextEEE": fn(P, Sp, Sp);
    url_request_parameter = "_ZN17storeservicescore10URLRequest19setRequestParameterERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEES9_": fn(P, Str, Str);
    url_request_run = "_ZN17storeservicescore10URLRequest3runEv": fn(P);
    url_request_error = "_ZNK17storeservicescore10URLRequest5errorEv": fn(P) -> Sp;
    url_request_response = "_ZNK17storeservicescore10URLRequest8responseEv": fn(P) -> Sp;
    url_response_message = "_ZNK17storeservicescore11URLResponse18underlyingResponseEv": fn(P) -> Sp;

    // ── Lease, keys and playlists ───────────────────────────────────────────
    lease_new = "_ZN22SVPlaybackLeaseManagerC2ERKNSt6__ndk18functionIFvRKiEEERKNS1_IFvRKNS0_10shared_ptrIN17storeservicescore19StoreErrorConditionEEEEEE": fn(P, *const StdFunction, *const StdFunction);
    lease_refresh_automatically = "_ZN22SVPlaybackLeaseManager25refreshLeaseAutomaticallyERKb": fn(P, *const u8);
    lease_request = "_ZN22SVPlaybackLeaseManager12requestLeaseERKb": fn(P, *const u8);
    lease_request_asset = "_ZN22SVPlaybackLeaseManager12requestAssetERKmRKNSt6__ndk16vectorINS2_12basic_stringIcNS2_11char_traitsIcEENS2_9allocatorIcEEEENS7_IS9_EEEERKb": fn(*mut SharedPtr, P, *const c_ulong, *const StdVector, *const u8);
    asset_response_valid = "_ZNK23SVPlaybackAssetResponse13hasValidAssetEv": fn(P) -> u8;
    asset_response_asset = "_ZNK23SVPlaybackAssetResponse13playbackAssetEv": fn(P) -> Sp;
    playback_asset_url = "_ZNK17storeservicescore13PlaybackAsset9URLStringEv": fn(*mut StdString<'static>, P);
    purchase_new = "_ZN17storeservicescore15PurchaseRequestC2ERKNSt6__ndk110shared_ptrINS_14RequestContextEEE": fn(P, Sp);
    purchase_dialog_actions = "_ZN17storeservicescore15PurchaseRequest23setProcessDialogActionsEb": fn(P, c_int);
    purchase_bag_key = "_ZN17storeservicescore15PurchaseRequest12setURLBagKeyERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(P, Str);
    purchase_buy_parameters = "_ZN17storeservicescore15PurchaseRequest16setBuyParametersERKNSt6__ndk112basic_stringIcNS1_11char_traitsIcEENS1_9allocatorIcEEEE": fn(P, Str);
    purchase_run = "_ZN17storeservicescore15PurchaseRequest3runEv": fn(P);
    purchase_response = "_ZNK17storeservicescore15PurchaseRequest8responseEv": fn(P) -> Sp;
    purchase_response_error = "_ZN17storeservicescore16PurchaseResponse5errorEv": fn(P) -> Sp;
    purchase_response_items = "_ZNK17storeservicescore16PurchaseResponse5itemsEv": fn(P) -> StdVector;
    purchase_item_assets = "_ZNK17storeservicescore12PurchaseItem6assetsEv": fn(P) -> StdVector;
    purchase_asset_url = "_ZNK17storeservicescore13PurchaseAsset3URLEv": fn(*mut StdString<'static>, P);
    foothill_instance = "_ZN21SVFootHillSessionCtrl8instanceEv": fn() -> P;
    foothill_reset = "_ZN21SVFootHillSessionCtrl16resetAllContextsEv": fn(P);
    foothill_persistent_key = "_ZN21SVFootHillSessionCtrl16getPersistentKeyERKNSt6__ndk112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEES8_S8_S8_S8_S8_S8_S8_": fn(*mut SharedPtr, P, Str, Str, Str, Str, Str, Str, Str, Str);
    foothill_decrypt_context = "_ZN21SVFootHillSessionCtrl14decryptContextERKNSt6__ndk112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEERKN11SVDecryptor15SVDecryptorTypeERKb": fn(*mut SharedPtr, P, P, *const c_int, *const u8);
    context_kd = "_ZNK18SVFootHillPContext9kdContextEv": fn(P) -> *const P;
    decrypt_sample = "NfcRKVnxuKZy04KWbdFu71Ou": fn(P, u32, *mut u8, *mut u8, usize) -> c_long;
}

// SAFETY: function pointers and vtable addresses in libraries that stay loaded.
unsafe impl Send for Apple {}
// SAFETY: as above; never written after resolve.
unsafe impl Sync for Apple {}

#[cfg(target_arch = "aarch64")]
unsafe extern "C" {
    fn lyra_sret_call5(
        func: *const c_void,
        sret: *mut c_void,
        a0: usize,
        a1: usize,
        a2: usize,
        a3: usize,
        a4: usize,
    );
    fn lyra_sret_call9(func: *const c_void, sret: *mut c_void, args: *const usize);
}

#[allow(clippy::too_many_arguments)]
impl Apple {
    pub unsafe fn call_device_guid_instance(&self, out: *mut SharedPtr) {
        // SAFETY: caller upholds symbol preconditions; trampoline puts `out` in x8 on aarch64.
        #[cfg(target_arch = "aarch64")]
        unsafe {
            lyra_sret_call5(
                self.device_guid_instance as *const c_void,
                out.cast(),
                0,
                0,
                0,
                0,
                0,
            );
        }
        // SAFETY: caller upholds symbol preconditions.
        #[cfg(not(target_arch = "aarch64"))]
        unsafe {
            (self.device_guid_instance)(out);
        }
    }

    pub unsafe fn call_device_guid_configure(
        &self,
        out: P,
        this: P,
        android_id: Str,
        empty: Str,
        api_level: *const c_uint,
        flag: *const u8,
    ) {
        // SAFETY: caller upholds symbol preconditions; trampoline puts `out` in x8 on aarch64.
        #[cfg(target_arch = "aarch64")]
        unsafe {
            lyra_sret_call5(
                self.device_guid_configure as *const c_void,
                out,
                this as usize,
                android_id as usize,
                empty as usize,
                api_level as usize,
                flag as usize,
            );
        }
        // SAFETY: caller upholds symbol preconditions.
        #[cfg(not(target_arch = "aarch64"))]
        unsafe {
            (self.device_guid_configure)(out, this, android_id, empty, api_level, flag);
        }
    }

    pub unsafe fn call_device_guid(&self, out: *mut SharedPtr, this: P) {
        // SAFETY: caller upholds symbol preconditions; trampoline puts `out` in x8 on aarch64.
        #[cfg(target_arch = "aarch64")]
        unsafe {
            lyra_sret_call5(
                self.device_guid as *const c_void,
                out.cast(),
                this as usize,
                0,
                0,
                0,
                0,
            );
        }
        // SAFETY: caller upholds symbol preconditions.
        #[cfg(not(target_arch = "aarch64"))]
        unsafe {
            (self.device_guid)(out, this);
        }
    }

    pub unsafe fn call_request_context_make_shared(&self, out: *mut SharedPtr, path: Str) {
        // SAFETY: caller upholds symbol preconditions; trampoline puts `out` in x8 on aarch64.
        #[cfg(target_arch = "aarch64")]
        unsafe {
            lyra_sret_call5(
                self.request_context_make_shared as *const c_void,
                out.cast(),
                path as usize,
                0,
                0,
                0,
                0,
            );
        }
        // SAFETY: caller upholds symbol preconditions.
        #[cfg(not(target_arch = "aarch64"))]
        unsafe {
            (self.request_context_make_shared)(out, path);
        }
    }

    pub unsafe fn call_request_context_init(&self, out: P, this: P, config: Sp) {
        // SAFETY: caller upholds symbol preconditions; trampoline puts `out` in x8 on aarch64.
        #[cfg(target_arch = "aarch64")]
        unsafe {
            lyra_sret_call5(
                self.request_context_init as *const c_void,
                out,
                this as usize,
                config as usize,
                0,
                0,
                0,
            );
        }
        // SAFETY: caller upholds symbol preconditions.
        #[cfg(not(target_arch = "aarch64"))]
        unsafe {
            (self.request_context_init)(out, this, config);
        }
    }

    pub unsafe fn call_request_context_storefront(
        &self,
        out: *mut StdString<'static>,
        this: P,
        bag: Sp,
    ) {
        // SAFETY: caller upholds symbol preconditions; trampoline puts `out` in x8 on aarch64.
        #[cfg(target_arch = "aarch64")]
        unsafe {
            lyra_sret_call5(
                self.request_context_storefront as *const c_void,
                out.cast(),
                this as usize,
                bag as usize,
                0,
                0,
                0,
            );
        }
        // SAFETY: caller upholds symbol preconditions.
        #[cfg(not(target_arch = "aarch64"))]
        unsafe {
            (self.request_context_storefront)(out, this, bag);
        }
    }

    pub unsafe fn call_request_context_fairplay(&self, out: *mut SharedPtr, this: P) {
        // SAFETY: caller upholds symbol preconditions; trampoline puts `out` in x8 on aarch64.
        #[cfg(target_arch = "aarch64")]
        unsafe {
            lyra_sret_call5(
                self.request_context_fairplay as *const c_void,
                out.cast(),
                this as usize,
                0,
                0,
                0,
                0,
            );
        }
        // SAFETY: caller upholds symbol preconditions.
        #[cfg(not(target_arch = "aarch64"))]
        unsafe {
            (self.request_context_fairplay)(out, this);
        }
    }

    pub unsafe fn call_presentation_make_shared(&self, out: *mut SharedPtr) {
        // SAFETY: caller upholds symbol preconditions; trampoline puts `out` in x8 on aarch64.
        #[cfg(target_arch = "aarch64")]
        unsafe {
            lyra_sret_call5(
                self.presentation_make_shared as *const c_void,
                out.cast(),
                0,
                0,
                0,
                0,
                0,
            );
        }
        // SAFETY: caller upholds symbol preconditions.
        #[cfg(not(target_arch = "aarch64"))]
        unsafe {
            (self.presentation_make_shared)(out);
        }
    }

    pub unsafe fn call_auth_flow_make_shared(&self, out: *mut SharedPtr, ctx: Sp) {
        // SAFETY: caller upholds symbol preconditions; trampoline puts `out` in x8 on aarch64.
        #[cfg(target_arch = "aarch64")]
        unsafe {
            lyra_sret_call5(
                self.auth_flow_make_shared as *const c_void,
                out.cast(),
                ctx as usize,
                0,
                0,
                0,
                0,
            );
        }
        // SAFETY: caller upholds symbol preconditions.
        #[cfg(not(target_arch = "aarch64"))]
        unsafe {
            (self.auth_flow_make_shared)(out, ctx);
        }
    }

    pub unsafe fn call_lease_request_asset(
        &self,
        out: *mut SharedPtr,
        this: P,
        adam: *const c_ulong,
        flavors: *const StdVector,
        offline: *const u8,
    ) {
        // SAFETY: caller upholds symbol preconditions; trampoline puts `out` in x8 on aarch64.
        #[cfg(target_arch = "aarch64")]
        unsafe {
            lyra_sret_call5(
                self.lease_request_asset as *const c_void,
                out.cast(),
                this as usize,
                adam as usize,
                flavors as usize,
                offline as usize,
                0,
            );
        }
        // SAFETY: caller upholds symbol preconditions.
        #[cfg(not(target_arch = "aarch64"))]
        unsafe {
            (self.lease_request_asset)(out, this, adam, flavors, offline);
        }
    }

    pub unsafe fn call_playback_asset_url(&self, out: *mut StdString<'static>, this: P) {
        // SAFETY: caller upholds symbol preconditions; trampoline puts `out` in x8 on aarch64.
        #[cfg(target_arch = "aarch64")]
        unsafe {
            lyra_sret_call5(
                self.playback_asset_url as *const c_void,
                out.cast(),
                this as usize,
                0,
                0,
                0,
                0,
            );
        }
        // SAFETY: caller upholds symbol preconditions.
        #[cfg(not(target_arch = "aarch64"))]
        unsafe {
            (self.playback_asset_url)(out, this);
        }
    }

    pub unsafe fn call_purchase_asset_url(&self, out: *mut StdString<'static>, this: P) {
        // SAFETY: caller upholds symbol preconditions; trampoline puts `out` in x8 on aarch64.
        #[cfg(target_arch = "aarch64")]
        unsafe {
            lyra_sret_call5(
                self.purchase_asset_url as *const c_void,
                out.cast(),
                this as usize,
                0,
                0,
                0,
                0,
            );
        }
        // SAFETY: caller upholds symbol preconditions.
        #[cfg(not(target_arch = "aarch64"))]
        unsafe {
            (self.purchase_asset_url)(out, this);
        }
    }

    pub unsafe fn call_foothill_persistent_key(
        &self,
        out: *mut SharedPtr,
        this: P,
        a0: Str,
        a1: Str,
        a2: Str,
        a3: Str,
        a4: Str,
        a5: Str,
        a6: Str,
        a7: Str,
    ) {
        // SAFETY: caller upholds symbol preconditions; trampoline puts `out` in x8 and 9 args.
        #[cfg(target_arch = "aarch64")]
        unsafe {
            let args = [
                this as usize,
                a0 as usize,
                a1 as usize,
                a2 as usize,
                a3 as usize,
                a4 as usize,
                a5 as usize,
                a6 as usize,
                a7 as usize,
            ];
            lyra_sret_call9(
                self.foothill_persistent_key as *const c_void,
                out.cast(),
                args.as_ptr(),
            );
        }
        // SAFETY: caller upholds symbol preconditions.
        #[cfg(not(target_arch = "aarch64"))]
        unsafe {
            (self.foothill_persistent_key)(out, this, a0, a1, a2, a3, a4, a5, a6, a7);
        }
    }

    pub unsafe fn call_foothill_decrypt_context(
        &self,
        out: *mut SharedPtr,
        this: P,
        key: P,
        kind: *const c_int,
        flag: *const u8,
    ) {
        // SAFETY: caller upholds symbol preconditions; trampoline puts `out` in x8 on aarch64.
        #[cfg(target_arch = "aarch64")]
        unsafe {
            lyra_sret_call5(
                self.foothill_decrypt_context as *const c_void,
                out.cast(),
                this as usize,
                key as usize,
                kind as usize,
                flag as usize,
                0,
            );
        }
        // SAFETY: caller upholds symbol preconditions.
        #[cfg(not(target_arch = "aarch64"))]
        unsafe {
            (self.foothill_decrypt_context)(out, this, key, kind, flag);
        }
    }
}

#[cfg(all(test, target_arch = "aarch64"))]
mod sret_tests {
    use super::*;

    #[repr(C)]
    #[derive(Debug, PartialEq, Eq)]
    struct BigRet {
        a: usize,
        b: usize,
        c: usize,
    }

    extern "C" fn ret5(a0: usize, a1: usize, a2: usize, a3: usize, a4: usize) -> BigRet {
        BigRet {
            a: a0 + a1,
            b: a2 + a3,
            c: a4,
        }
    }

    #[allow(clippy::too_many_arguments)]
    extern "C" fn ret9(
        a0: usize,
        a1: usize,
        a2: usize,
        a3: usize,
        a4: usize,
        a5: usize,
        a6: usize,
        a7: usize,
        a8: usize,
    ) -> BigRet {
        BigRet {
            a: a0 + a1 + a2,
            b: a3 + a4 + a5,
            c: a6 + a7 + a8,
        }
    }

    #[test]
    fn trampolines_pass_sret_in_x8_and_all_arguments() {
        let mut out = BigRet { a: 0, b: 0, c: 0 };
        // SAFETY: `ret5` returns a 24-byte #[repr(C)] struct via AAPCS64 x8.
        unsafe {
            lyra_sret_call5(
                ret5 as *const c_void,
                (&raw mut out).cast(),
                10,
                20,
                30,
                40,
                50,
            );
        }
        assert_eq!(
            out,
            BigRet {
                a: 30,
                b: 70,
                c: 50
            }
        );

        let args = [1usize, 2, 3, 4, 5, 6, 7, 8, 9];
        // SAFETY: `ret9` returns a 24-byte #[repr(C)] struct via AAPCS64 x8 with 9 args.
        unsafe {
            lyra_sret_call9(ret9 as *const c_void, (&raw mut out).cast(), args.as_ptr());
        }
        assert_eq!(out, BigRet { a: 6, b: 15, c: 24 });
    }
}
