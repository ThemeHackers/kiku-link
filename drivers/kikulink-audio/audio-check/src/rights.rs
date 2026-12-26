//! Copy protection the way a player asks Windows for it, without a licence:
//! a policy for the stream's "output trust authority". Microsoft describes it
//! under "Protected User Mode Audio (PUMA)"; any WASAPI program may do it.
//!
//! Windows then hands the rights to the driver, if it trusts the driver.

use windows::Win32::Foundation::E_NOTIMPL;
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFAttributes_Impl, IMFCollection, IMFOutputPolicy, IMFOutputPolicy_Impl, IMFOutputSchema,
    IMFOutputSchema_Impl, IMFOutputTrustAuthority, IMFTrustedOutput, MF_ATTRIBUTE_TYPE, MF_ATTRIBUTES_MATCH_TYPE,
    MF_E_ATTRIBUTENOTFOUND, MFCreateCollection, MFPROTECTION_TRUSTEDAUDIODRIVERS, PEACTION_PLAY,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::core::{BOOL, GUID, IUnknown, PCWSTR, PWSTR, Ref, Result, implement};

/// The security level Microsoft names for audio drivers
const DRM_LEVEL: u32 = 1300;
/// MAKE_MFPROTECTIONDATA_TRUSTEDAUDIODRIVERS2 (mfidl.h)
const NO_DIGITAL_OUTPUT: u32 = 0x1_0000;
const COPY_OK: u32 = 0x4_0000;
/// Any GUID will do: who wrote the policy
const ORIGINATOR: GUID = GUID::from_u128(0x5d0f7c55_93a4_4c1e_8b0a_3f6f0e2a9c41);

/// The rights to ask for
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rights {
    pub copy_protect: bool,
    pub no_digital_output: bool,
}

impl Rights {
    fn data(self) -> u32 {
        let digital = if self.no_digital_output { NO_DIGITAL_OUTPUT } else { 0 };
        let copy = if self.copy_protect { 0 } else { COPY_OK };
        digital | copy | DRM_LEVEL
    }
}

/// An empty IMFAttributes, which both interfaces below are based on
macro_rules! no_attributes {
    ($type:ident) => {
        #[allow(non_snake_case)]
        impl IMFAttributes_Impl for $type {
            fn GetItem(&self, _: *const GUID, _: *mut PROPVARIANT) -> Result<()> {
                Err(MF_E_ATTRIBUTENOTFOUND.into())
            }
            fn GetItemType(&self, _: *const GUID) -> Result<MF_ATTRIBUTE_TYPE> {
                Err(MF_E_ATTRIBUTENOTFOUND.into())
            }
            fn CompareItem(&self, _: *const GUID, _: *const PROPVARIANT) -> Result<BOOL> {
                Ok(false.into())
            }
            fn Compare(&self, _: Ref<IMFAttributes>, _: MF_ATTRIBUTES_MATCH_TYPE) -> Result<BOOL> {
                Ok(false.into())
            }
            fn GetUINT32(&self, _: *const GUID) -> Result<u32> {
                Err(MF_E_ATTRIBUTENOTFOUND.into())
            }
            fn GetUINT64(&self, _: *const GUID) -> Result<u64> {
                Err(MF_E_ATTRIBUTENOTFOUND.into())
            }
            fn GetDouble(&self, _: *const GUID) -> Result<f64> {
                Err(MF_E_ATTRIBUTENOTFOUND.into())
            }
            fn GetGUID(&self, _: *const GUID) -> Result<GUID> {
                Err(MF_E_ATTRIBUTENOTFOUND.into())
            }
            fn GetStringLength(&self, _: *const GUID) -> Result<u32> {
                Err(MF_E_ATTRIBUTENOTFOUND.into())
            }
            fn GetString(&self, _: *const GUID, _: PWSTR, _: u32, _: *mut u32) -> Result<()> {
                Err(MF_E_ATTRIBUTENOTFOUND.into())
            }
            fn GetAllocatedString(&self, _: *const GUID, _: *mut PWSTR, _: *mut u32) -> Result<()> {
                Err(MF_E_ATTRIBUTENOTFOUND.into())
            }
            fn GetBlobSize(&self, _: *const GUID) -> Result<u32> {
                Err(MF_E_ATTRIBUTENOTFOUND.into())
            }
            fn GetBlob(&self, _: *const GUID, _: *mut u8, _: u32, _: *mut u32) -> Result<()> {
                Err(MF_E_ATTRIBUTENOTFOUND.into())
            }
            fn GetAllocatedBlob(&self, _: *const GUID, _: *mut *mut u8, _: *mut u32) -> Result<()> {
                Err(MF_E_ATTRIBUTENOTFOUND.into())
            }
            fn GetUnknown(&self, _: *const GUID, _: *const GUID, _: *mut *mut core::ffi::c_void) -> Result<()> {
                Err(MF_E_ATTRIBUTENOTFOUND.into())
            }
            fn SetItem(&self, _: *const GUID, _: *const PROPVARIANT) -> Result<()> {
                Err(E_NOTIMPL.into())
            }
            fn DeleteItem(&self, _: *const GUID) -> Result<()> {
                Ok(())
            }
            fn DeleteAllItems(&self) -> Result<()> {
                Ok(())
            }
            fn SetUINT32(&self, _: *const GUID, _: u32) -> Result<()> {
                Err(E_NOTIMPL.into())
            }
            fn SetUINT64(&self, _: *const GUID, _: u64) -> Result<()> {
                Err(E_NOTIMPL.into())
            }
            fn SetDouble(&self, _: *const GUID, _: f64) -> Result<()> {
                Err(E_NOTIMPL.into())
            }
            fn SetGUID(&self, _: *const GUID, _: *const GUID) -> Result<()> {
                Err(E_NOTIMPL.into())
            }
            fn SetString(&self, _: *const GUID, _: &PCWSTR) -> Result<()> {
                Err(E_NOTIMPL.into())
            }
            fn SetBlob(&self, _: *const GUID, _: *const u8, _: u32) -> Result<()> {
                Err(E_NOTIMPL.into())
            }
            fn SetUnknown(&self, _: *const GUID, _: Ref<IUnknown>) -> Result<()> {
                Err(E_NOTIMPL.into())
            }
            fn LockStore(&self) -> Result<()> {
                Ok(())
            }
            fn UnlockStore(&self) -> Result<()> {
                Ok(())
            }
            fn GetCount(&self) -> Result<u32> {
                Ok(0)
            }
            fn GetItemByIndex(&self, _: u32, _: *mut GUID, _: *mut PROPVARIANT) -> Result<()> {
                Err(MF_E_ATTRIBUTENOTFOUND.into())
            }
            fn CopyAllItems(&self, _: Ref<IMFAttributes>) -> Result<()> {
                Ok(())
            }
        }
    };
}

#[implement(IMFOutputPolicy)]
struct Policy(Rights);
no_attributes!(Policy_Impl);

#[allow(non_snake_case)]
impl IMFOutputPolicy_Impl for Policy_Impl {
    fn GenerateRequiredSchemas(&self, _: u32, _: &GUID, _: *const GUID, _: u32) -> Result<IMFCollection> {
        let schema: IMFOutputSchema = Schema(self.0).into();
        // SAFETY: plain COM calls on live objects.
        unsafe {
            let all = MFCreateCollection()?;
            all.AddElement(&schema)?;
            Ok(all)
        }
    }

    fn GetOriginatorID(&self) -> Result<GUID> {
        Ok(ORIGINATOR)
    }

    fn GetMinimumGRLVersion(&self) -> Result<u32> {
        Ok(0)
    }
}

#[implement(IMFOutputSchema)]
struct Schema(Rights);
no_attributes!(Schema_Impl);

#[allow(non_snake_case)]
impl IMFOutputSchema_Impl for Schema_Impl {
    fn GetSchemaType(&self) -> Result<GUID> {
        Ok(MFPROTECTION_TRUSTEDAUDIODRIVERS)
    }

    fn GetConfigurationData(&self) -> Result<u32> {
        Ok(self.0.data())
    }

    fn GetOriginatorID(&self) -> Result<GUID> {
        Ok(ORIGINATOR)
    }
}

/// A stream's policy. Microsoft's page says that releasing the objects clears
/// it, but the driver keeps the rights then until the stream goes, so
/// [`Protected::lift`] sets a policy that allows everything.
pub struct Protected {
    authority: IMFOutputTrustAuthority,
    _output: IMFTrustedOutput,
}

impl Protected {
    /// Sets the rights of a stream that runs. Fails if Windows does not trust
    /// the driver.
    pub fn new(output: IMFTrustedOutput, rights: Rights) -> Result<Self> {
        // SAFETY: plain COM calls on live objects.
        unsafe {
            for index in 0..output.GetOutputTrustAuthorityCount()? {
                let authority = output.GetOutputTrustAuthorityByIndex(index)?;
                if authority.GetAction()? == PEACTION_PLAY {
                    set(&authority, rights)?;
                    return Ok(Self { authority, _output: output });
                }
            }
        }
        Err(E_NOTIMPL.into())
    }

    /// Ends the protection while the stream goes on
    pub fn lift(self) -> Result<()> {
        set(&self.authority, Rights { copy_protect: false, no_digital_output: false })
    }
}

fn set(authority: &IMFOutputTrustAuthority, rights: Rights) -> Result<()> {
    let policy: IMFOutputPolicy = Policy(rights).into();
    let (mut ticket, mut length) = (std::ptr::null_mut(), 0);
    // SAFETY: a live object, and both results are ours. Audio has no tickets.
    unsafe { authority.SetPolicy(Some(&[Some(policy)]), Some(&mut ticket), Some(&mut length)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rights_are_the_macros_of_mfidl() {
        let data = |copy_protect, no_digital_output| Rights { copy_protect, no_digital_output }.data();
        assert_eq!(data(true, false), 0x0514);
        assert_eq!(data(false, true), 0x5_0514);
        assert_eq!(data(true, true), 0x1_0514);
    }
}
