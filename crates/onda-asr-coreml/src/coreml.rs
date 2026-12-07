//! Thin wrapper over CoreML models and multi-arrays. This is the only module
//! in the crate allowed to use `unsafe`.
//!
//! Every CoreML call runs inside [`guarded`]: an Objective-C exception
//! unwinding into Rust aborts the process, so it becomes an error instead.
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::ffi::c_void;
use std::marker::PhantomData;
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::ptr::NonNull;

use block2::StackBlock;
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2_core_ml::{
    MLComputeUnits, MLDictionaryFeatureProvider, MLFeatureProvider, MLFeatureValue, MLModel,
    MLModelConfiguration, MLMultiArray, MLMultiArrayDataType, MLPredictionOptions,
};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSInteger, NSNumber, NSString, NSURL};

use crate::tensor::{Tensor, is_row_major, offsets, storage_len};

/// Hardware a model may run on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComputeUnits {
    CpuOnly,
    CpuAndNeuralEngine,
}

/// A compiled CoreML model (`.mlmodelc`).
pub(crate) struct Model {
    model: Retained<MLModel>,
    options: Retained<MLPredictionOptions>,
}

// SAFETY: MLModel and MLPredictionOptions are not bound to the thread that
// created them; Apple documents MLModel predictions as callable from any
// thread. `Model` is not `Sync`, so it is used by one thread at a time.
unsafe impl Send for Model {}

impl Model {
    /// Loads (and, on first use, compiles for the device) the model at `path`.
    pub(crate) fn load(path: &Path, units: ComputeUnits) -> Result<Model, String> {
        let url = NSURL::from_file_path(path)
            .ok_or_else(|| format!("invalid model path {}", path.display()))?;
        let units = match units {
            ComputeUnits::CpuOnly => MLComputeUnits::CPUOnly,
            ComputeUnits::CpuAndNeuralEngine => MLComputeUnits::CPUAndNeuralEngine,
        };
        // SAFETY: a fresh configuration is configured with valid enum values
        // and passed with a valid file URL.
        let model = guarded("loading the model", || unsafe {
            let config = MLModelConfiguration::new();
            config.setComputeUnits(units);
            config.setAllowLowPrecisionAccumulationOnGPU(true);
            MLModel::modelWithContentsOfURL_configuration_error(&url, &config)
        })?
        .map_err(|error| describe(&error))?;
        // SAFETY: default prediction options have no preconditions.
        let options = guarded("creating prediction options", || unsafe {
            MLPredictionOptions::new()
        })?;
        Ok(Model { model, options })
    }

    /// Runs one synchronous prediction with pre-bound owned inputs.
    pub(crate) fn predict_bound(&self, input: &BoundInputs) -> Result<Features, String> {
        self.predict_provider(&input.provider)
    }

    /// Runs one synchronous prediction borrowing temporary input arrays for
    /// the duration of the call.
    pub(crate) fn predict_borrowed(
        &self,
        arrays: &[(&str, &ArrayRef<'_>)],
    ) -> Result<Features, String> {
        let pairs: Vec<(&str, &MLMultiArray)> = arrays
            .iter()
            .map(|(name, array)| (*name, &*array.array))
            .collect();
        let provider = build_provider(&pairs)?;
        self.predict_provider(&provider)
    }

    /// Runs one synchronous prediction forwarding outputs from an earlier step.
    pub(crate) fn predict(&self, input: &Features) -> Result<Features, String> {
        self.predict_provider(&input.provider)
    }

    fn predict_provider(
        &self,
        provider: &ProtocolObject<dyn MLFeatureProvider>,
    ) -> Result<Features, String> {
        // SAFETY: both arguments are valid objects; the call is synchronous and
        // any borrowed inputs remain valid for the whole call.
        let output = guarded("prediction", || unsafe {
            self.model
                .predictionFromFeatures_options_error(provider, &self.options)
        })?
        .map_err(|error| describe(&error))?;
        Ok(Features { provider: output })
    }
}

/// Owned `MLMultiArray` buffers bound into a CoreML feature provider.
///
/// The provider holds references to the same backing arrays, so mutations only
/// go through `&mut BoundInputs`, preventing concurrent access with prediction.
pub(crate) struct BoundInputs {
    arrays: Vec<Array>,
    provider: Retained<ProtocolObject<dyn MLFeatureProvider>>,
}

// SAFETY: owned arrays and an immutable dictionary feature provider over them
// have no thread affinity; `BoundInputs` is not `Sync`.
unsafe impl Send for BoundInputs {}

impl BoundInputs {
    /// Wraps `named` arrays into a reusable feature provider.
    pub(crate) fn new(named: Vec<(&str, Array)>) -> Result<BoundInputs, String> {
        let pairs: Vec<(&str, &MLMultiArray)> = named
            .iter()
            .map(|(name, array)| (*name, &*array.array))
            .collect();
        let provider = build_provider(&pairs)?;
        let arrays = named.into_iter().map(|(_, array)| array).collect();
        Ok(BoundInputs { arrays, provider })
    }

    /// Overwrites the `f32` input at `index` in row-major order.
    pub(crate) fn write_f32(&mut self, index: usize, values: &[f32]) -> Result<(), String> {
        self.arrays
            .get_mut(index)
            .ok_or_else(|| format!("input index {index} out of range"))?
            .write_f32(values)
    }

    /// Overwrites the `i32` input at `index` in row-major order.
    pub(crate) fn write_i32(&mut self, index: usize, values: &[i32]) -> Result<(), String> {
        self.arrays
            .get_mut(index)
            .ok_or_else(|| format!("input index {index} out of range"))?
            .write_i32(values)
    }
}

/// Read-only named model outputs.
pub(crate) struct Features {
    provider: Retained<ProtocolObject<dyn MLFeatureProvider>>,
}

// SAFETY: feature providers are plain immutable containers with no thread
// affinity; `Features` is not `Sync`.
unsafe impl Send for Features {}

fn build_provider(
    arrays: &[(&str, &MLMultiArray)],
) -> Result<Retained<ProtocolObject<dyn MLFeatureProvider>>, String> {
    let keys: Vec<Retained<NSString>> = arrays
        .iter()
        .map(|(name, _)| NSString::from_str(name))
        .collect();
    // SAFETY: wrapping a valid multi-array in a feature value.
    let values: Vec<Retained<MLFeatureValue>> = guarded("wrapping inputs", || {
        arrays
            .iter()
            .map(|(_, array)| unsafe { MLFeatureValue::featureValueWithMultiArray(array) })
            .collect()
    })?;
    let key_refs: Vec<&NSString> = keys.iter().map(|key| &**key).collect();
    let value_refs: Vec<&AnyObject> = values.iter().map(|value| -> &AnyObject { value }).collect();
    let dictionary = NSDictionary::<NSString, AnyObject>::from_slices(&key_refs, &value_refs);
    // SAFETY: every value in the dictionary is an MLFeatureValue, which
    // is what the initializer expects.
    let provider = guarded("creating inputs", || unsafe {
        MLDictionaryFeatureProvider::initWithDictionary_error(
            MLDictionaryFeatureProvider::alloc(),
            &dictionary,
        )
    })?
    .map_err(|error| describe(&error))?;
    Ok(ProtocolObject::from_retained(provider))
}

impl Features {
    /// Read-only handle to the multi-array feature called `name`.
    pub(crate) fn array(&self, name: &str) -> Result<ArrayRef<'_>, String> {
        let key = NSString::from_str(name);
        // SAFETY: querying a feature provider by name has no preconditions.
        let value = guarded("reading an output", || unsafe {
            self.provider.featureValueForName(&key)
        })?
        .ok_or_else(|| format!("missing output {name}"))?;
        // SAFETY: returns nil for non-array features, handled below.
        let array = guarded("reading an output", || unsafe { value.multiArrayValue() })?
            .ok_or_else(|| format!("output {name} is not a multi-array"))?;
        Ok(ArrayRef {
            array,
            _borrow: PhantomData,
        })
    }
}

/// A borrowed read-only `MLMultiArray` view. Not `Send` or `Sync`, so aliased
/// output buffers cannot escape across threads or be mutated.
pub(crate) struct ArrayRef<'a> {
    array: Retained<MLMultiArray>,
    _borrow: PhantomData<&'a MLMultiArray>,
}

/// An `MLMultiArray` of `f32`, `f16` (stored as `u16` bits), or `i32` scalars.
pub(crate) struct Array {
    array: Retained<MLMultiArray>,
}

// SAFETY: a multi-array owns its buffer and has no thread affinity; `Array`
// is not `Sync`, so the buffer is never accessed from two threads at once.
unsafe impl Send for Array {}

impl Array {
    /// A zeroed `f32` array.
    pub(crate) fn zeros_f32(shape: &[usize]) -> Result<Array, String> {
        let count = checked_element_count(shape)?;
        let mut array = Array::new(shape, MLMultiArrayDataType::Float32)?;
        array.write_f32(&vec![0.0; count])?;
        Ok(array)
    }

    /// A zeroed `f16` array.
    pub(crate) fn zeros_f16(shape: &[usize]) -> Result<Array, String> {
        let count = checked_element_count(shape)?;
        let mut array = Array::new(shape, MLMultiArrayDataType::Float16)?;
        array.write_f16(&vec![0; count])?;
        Ok(array)
    }

    /// A zeroed `i32` array.
    pub(crate) fn zeros_i32(shape: &[usize]) -> Result<Array, String> {
        let count = checked_element_count(shape)?;
        let mut array = Array::new(shape, MLMultiArrayDataType::Int32)?;
        array.write_i32(&vec![0; count])?;
        Ok(array)
    }

    fn new(shape: &[usize], data_type: MLMultiArrayDataType) -> Result<Array, String> {
        let _ = checked_element_count(shape)?;
        let dims: Vec<Retained<NSNumber>> = shape
            .iter()
            .map(|&dim| {
                isize::try_from(dim)
                    .map(NSNumber::new_isize)
                    .map_err(|_| format!("dimension {dim} overflows isize"))
            })
            .collect::<Result<_, _>>()?;
        let shape = NSArray::from_retained_slice(&dims);
        // SAFETY: a valid shape and a supported data type.
        let array = guarded("creating a multi-array", || unsafe {
            MLMultiArray::initWithShape_dataType_error(MLMultiArray::alloc(), &shape, data_type)
        })?
        .map_err(|error| describe(&error))?;
        Ok(Array { array })
    }

    /// Overwrites the `f32` array with `values` in row-major order.
    pub(crate) fn write_f32(&mut self, values: &[f32]) -> Result<(), String> {
        self.write(MLMultiArrayDataType::Float32, values)
    }

    /// Overwrites the `f16` array with raw IEEE-754 binary16 `values` in
    /// row-major order.
    pub(crate) fn write_f16(&mut self, values: &[u16]) -> Result<(), String> {
        self.write(MLMultiArrayDataType::Float16, values)
    }

    /// Overwrites the `i32` array with `values` in row-major order.
    pub(crate) fn write_i32(&mut self, values: &[i32]) -> Result<(), String> {
        self.write(MLMultiArrayDataType::Int32, values)
    }

    /// Borrows this owned array as a read-only view.
    pub(crate) fn as_ref(&self) -> ArrayRef<'_> {
        ArrayRef {
            array: self.array.clone(),
            _borrow: PhantomData,
        }
    }

    /// Converts this uniquely owned array into a read-only [`OwnedArray`].
    pub(crate) fn into_owned(self) -> OwnedArray {
        OwnedArray { array: self.array }
    }

    fn write<T: Scalar>(
        &mut self,
        data_type: MLMultiArrayDataType,
        values: &[T],
    ) -> Result<(), String> {
        self.as_ref().check_type(data_type)?;
        let shape = self.as_ref().shape()?;
        let expected = checked_element_count(&shape)?;
        if values.len() != expected {
            return Err(format!("expected {expected} values, got {}", values.len()));
        }
        let outcome: RefCell<Result<(), String>> =
            RefCell::new(Err("multi-array write handler did not run".to_owned()));
        let handler = StackBlock::new(
            |bytes: NonNull<c_void>, size: NSInteger, strides: NonNull<NSArray<NSNumber>>| {
                let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
                    // SAFETY: CoreML passes a valid strides array for the
                    // duration of the call.
                    let strides = numbers(unsafe { strides.as_ref() })?;
                    let len = storage_len(&shape, &strides)
                        .ok_or_else(|| "invalid strides".to_owned())?;
                    let byte_size = usize::try_from(size)
                        .map_err(|_| "negative multi-array buffer size".to_owned())?;
                    let needed = len
                        .checked_mul(size_of::<T>())
                        .ok_or_else(|| "multi-array byte size overflow".to_owned())?;
                    if needed > byte_size {
                        return Err("buffer smaller than its shape".to_owned());
                    }
                    let base = bytes.as_ptr().cast::<u8>();
                    if is_row_major(&shape, &strides) {
                        let copy_bytes = values
                            .len()
                            .checked_mul(size_of::<T>())
                            .ok_or_else(|| "multi-array byte size overflow".to_owned())?;
                        // SAFETY: a row-major buffer of `values.len()` scalars spans
                        // `copy_bytes <= needed <= byte_size`, the buffer is exclusively
                        // owned inside the handler, and `values` cannot overlap it.
                        unsafe {
                            std::ptr::copy_nonoverlapping(
                                values.as_ptr().cast::<u8>(),
                                base,
                                copy_bytes,
                            );
                        }
                        return Ok(());
                    }
                    for (value, offset) in values.iter().zip(offsets(&shape, &strides)) {
                        let byte_offset = offset
                            .checked_mul(size_of::<T>())
                            .ok_or_else(|| "multi-array offset overflow".to_owned())?;
                        // SAFETY: every offset is below `len`, checked against
                        // `byte_size` above, and `write_unaligned` handles arbitrary
                        // buffer alignment.
                        unsafe { base.add(byte_offset).cast::<T>().write_unaligned(*value) };
                    }
                    Ok(())
                }))
                .unwrap_or_else(|_| Err("multi-array write handler panicked".to_owned()));
                *outcome.borrow_mut() = result;
            },
        );
        // SAFETY: the handler runs synchronously and only touches the buffer
        // within the bounds checked above.
        guarded("writing a multi-array", || unsafe {
            self.array.getMutableBytesWithHandler(&handler)
        })?;
        outcome.into_inner()
    }
}

impl ArrayRef<'_> {
    /// Retains a read-only handle to this array beyond the current [`Features`]
    /// borrow so CoreML outputs can be forwarded without copying.
    pub(crate) fn to_owned(&self) -> OwnedArray {
        OwnedArray {
            array: self.array.clone(),
        }
    }

    /// Copies an `f32` array out, keeping CoreML's strides.
    pub(crate) fn read_f32(&self) -> Result<Tensor, String> {
        self.check_type(MLMultiArrayDataType::Float32)?;
        let shape = self.shape()?;
        let _ = checked_element_count(&shape)?;
        // SAFETY: reading the strides property has no preconditions.
        let strides = numbers(&*guarded("reading strides", || unsafe {
            self.array.strides()
        })?)?;
        let len = storage_len(&shape, &strides).ok_or_else(|| "invalid strides".to_owned())?;
        Ok(Tensor {
            data: self.read(len)?,
            shape,
            strides,
        })
    }

    /// Copies a `Float32` or `Float16` array out as `f32` in row-major order.
    pub(crate) fn read_f32_row_major(&self) -> Result<Vec<f32>, String> {
        // SAFETY: reading the data type property has no preconditions.
        let data_type = guarded("reading a data type", || unsafe { self.array.dataType() })?;
        let shape = self.shape()?;
        let count = checked_element_count(&shape)?;
        // SAFETY: reading the strides property has no preconditions.
        let strides = numbers(&*guarded("reading strides", || unsafe {
            self.array.strides()
        })?)?;
        let len = storage_len(&shape, &strides).ok_or_else(|| "invalid strides".to_owned())?;
        let row_major = is_row_major(&shape, &strides);
        if data_type == MLMultiArrayDataType::Float32 {
            let data = self.read::<f32>(len)?;
            if row_major {
                return Ok(data[..count.min(len)].to_vec());
            }
            return Ok(offsets(&shape, &strides)
                .map(|offset| data.get(offset).copied().unwrap_or(0.0))
                .collect());
        }
        if data_type == MLMultiArrayDataType::Float16 {
            let data = self.read::<u16>(len)?;
            if row_major {
                return Ok(data[..count.min(len)]
                    .iter()
                    .copied()
                    .map(f16_to_f32)
                    .collect());
            }
            return Ok(offsets(&shape, &strides)
                .map(|offset| f16_to_f32(data.get(offset).copied().unwrap_or(0)))
                .collect());
        }
        Err(format!("unexpected multi-array type {data_type:?}"))
    }

    /// Copies an `i32` array out in row-major order.
    pub(crate) fn read_i32s(&self) -> Result<Vec<i32>, String> {
        self.check_type(MLMultiArrayDataType::Int32)?;
        let shape = self.shape()?;
        // SAFETY: reading the strides property has no preconditions.
        let strides = numbers(&*guarded("reading strides", || unsafe {
            self.array.strides()
        })?)?;
        let len = storage_len(&shape, &strides).ok_or_else(|| "invalid strides".to_owned())?;
        let data = self.read::<i32>(len)?;
        if is_row_major(&shape, &strides) {
            let count = checked_element_count(&shape)?.min(len);
            return Ok(data[..count].to_vec());
        }
        Ok(offsets(&shape, &strides)
            .map(|offset| data.get(offset).copied().unwrap_or(0))
            .collect())
    }

    /// The first scalar of an `i32` array.
    pub(crate) fn first_i32(&self) -> Result<i32, String> {
        self.check_type(MLMultiArrayDataType::Int32)?;
        let shape = self.shape()?;
        if checked_element_count(&shape)? == 0 {
            return Err("empty multi-array".to_owned());
        }
        self.read::<i32>(1)?
            .into_iter()
            .next()
            .ok_or_else(|| "empty multi-array".to_owned())
    }

    /// The first scalar of an `f32` array.
    pub(crate) fn first_f32(&self) -> Result<f32, String> {
        self.check_type(MLMultiArrayDataType::Float32)?;
        let shape = self.shape()?;
        if checked_element_count(&shape)? == 0 {
            return Err("empty multi-array".to_owned());
        }
        self.read::<f32>(1)?
            .into_iter()
            .next()
            .ok_or_else(|| "empty multi-array".to_owned())
    }

    /// The first `len` scalars of storage.
    fn read<T: Scalar>(&self, len: usize) -> Result<Vec<T>, String> {
        let outcome: RefCell<Result<Vec<T>, String>> =
            RefCell::new(Err("multi-array read handler did not run".to_owned()));
        let handler = StackBlock::new(|bytes: NonNull<c_void>, size: NSInteger| {
            let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
                let byte_size = usize::try_from(size)
                    .map_err(|_| "negative multi-array buffer size".to_owned())?;
                let needed = len
                    .checked_mul(size_of::<T>())
                    .ok_or_else(|| "multi-array byte size overflow".to_owned())?;
                if needed > byte_size {
                    return Err("buffer smaller than its shape".to_owned());
                }
                let mut out = vec![T::default(); len];
                if needed > 0 {
                    // SAFETY: `bytes` stays valid for `byte_size >= needed` bytes during the call,
                    // `out` has `len` initialized `T` elements, and byte-wise copy avoids
                    // alignment assumptions on `bytes`.
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            bytes.as_ptr().cast::<u8>(),
                            out.as_mut_ptr().cast::<u8>(),
                            needed,
                        );
                    }
                }
                Ok(out)
            }))
            .unwrap_or_else(|_| Err("multi-array read handler panicked".to_owned()));
            *outcome.borrow_mut() = result;
        });
        // SAFETY: the handler runs synchronously and reads within bounds.
        guarded("reading a multi-array", || unsafe {
            self.array.getBytesWithHandler(&handler)
        })?;
        outcome.into_inner()
    }

    /// The array's dimensions.
    pub(crate) fn shape(&self) -> Result<Vec<usize>, String> {
        // SAFETY: reading the shape property has no preconditions.
        numbers(&*guarded("reading a shape", || unsafe {
            self.array.shape()
        })?)
    }

    fn check_type(&self, want: MLMultiArrayDataType) -> Result<(), String> {
        // SAFETY: reading the data type property has no preconditions.
        let actual = guarded("reading a data type", || unsafe { self.array.dataType() })?;
        if actual != want {
            return Err(format!("unexpected multi-array type {actual:?}"));
        }
        Ok(())
    }
}

/// A read-only owned `MLMultiArray` handle that can be held across steps and
/// passed into [`Model::predict_borrowed`] without copying.
pub(crate) struct OwnedArray {
    array: Retained<MLMultiArray>,
}

// SAFETY: `OwnedArray` exposes no mutation methods, CoreML predictions borrow
// inputs synchronously, and `OwnedArray` is not `Sync`.
unsafe impl Send for OwnedArray {}

impl OwnedArray {
    /// Borrows this owned array as a read-only view.
    pub(crate) fn as_ref(&self) -> ArrayRef<'_> {
        ArrayRef {
            array: self.array.clone(),
            _borrow: PhantomData,
        }
    }
}

/// Encodes an IEEE-754 single-precision float as binary16 bits with
/// round-to-nearest-even rounding.
pub(crate) fn f32_to_f16(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xFF) as i32;
    let frac = bits & 0x007F_FFFF;

    if exp == 0xFF {
        if frac == 0 {
            return sign | 0x7C00;
        }
        let payload = (frac >> 13).max(1) as u16;
        return sign | 0x7E00 | (payload & 0x03FF);
    }

    let unbiased = exp - 127;
    if unbiased > 15 {
        return sign | 0x7C00;
    }

    if unbiased < -14 {
        if exp == 0 || unbiased < -25 {
            return sign;
        }
        let mant = 0x0080_0000 | frac;
        let shift = (-1 - unbiased) as u32;
        let half_bit = 1u32 << (shift - 1);
        let sticky_mask = half_bit - 1;
        let mut out_mant = mant >> shift;
        let round_bit = mant & half_bit;
        let sticky = mant & sticky_mask;
        if round_bit != 0 && (sticky != 0 || (out_mant & 1) != 0) {
            out_mant += 1;
        }
        return sign | (out_mant as u16);
    }

    let f16_exp = ((unbiased + 15) as u16) << 10;
    let mut out_mant = (frac >> 13) as u16;
    let round_bit = frac & 0x1000;
    let sticky = frac & 0x0FFF;
    if round_bit != 0 && (sticky != 0 || (out_mant & 1) != 0) {
        out_mant += 1;
        if out_mant == 0x0400 {
            return sign | (f16_exp + 0x0400);
        }
    }
    sign | f16_exp | out_mant
}

/// Decodes IEEE-754 binary16 bits to `f32`.
pub(crate) fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exp = u32::from((bits >> 10) & 0x1F);
    let frac = u32::from(bits & 0x03FF);

    let f32_bits = if exp == 0 {
        if frac == 0 {
            sign
        } else {
            let shift = frac.leading_zeros() - 21;
            let norm_frac = (frac << shift) & 0x03FF;
            let unbiased = 1 - 15 - (shift as i32);
            let f32_exp = ((unbiased + 127) as u32) << 23;
            sign | f32_exp | (norm_frac << 13)
        }
    } else if exp == 0x1F {
        if frac == 0 {
            sign | 0x7F80_0000
        } else {
            sign | 0x7FC0_0000 | (frac << 13)
        }
    } else {
        let f32_exp = (exp + (127 - 15)) << 23;
        sign | f32_exp | (frac << 13)
    };
    f32::from_bits(f32_bits)
}

/// Primitive scalar types whose bit patterns have no padding bytes and can be
/// safely copied byte-for-byte.
///
/// # Safety
///
/// Implementors must be initialized plain-old-data numeric primitives with no
/// uninitialized padding bytes or invalid bit patterns.
unsafe trait Scalar: Copy + Default {}
unsafe impl Scalar for f32 {}
unsafe impl Scalar for i32 {}
unsafe impl Scalar for u16 {}

fn checked_element_count(shape: &[usize]) -> Result<usize, String> {
    shape
        .iter()
        .try_fold(1usize, |acc, &dim| acc.checked_mul(dim))
        .ok_or_else(|| "multi-array element count overflows usize".to_owned())
}

fn numbers(array: &NSArray<NSNumber>) -> Result<Vec<usize>, String> {
    array
        .iter()
        .map(|number| {
            usize::try_from(number.as_isize())
                .map_err(|_| format!("negative tensor dimension {}", number.as_isize()))
        })
        .collect()
}

/// Runs `f`, turning an Objective-C exception thrown inside it into an
/// error. Rust panics pass through unchanged.
fn guarded<R>(what: &str, f: impl FnOnce() -> R) -> Result<R, String> {
    objc2::exception::catch(AssertUnwindSafe(f)).map_err(|exception| match exception {
        Some(exception) => format!("{what} raised {exception:?}"),
        None => format!("{what} raised an exception"),
    })
}

fn describe(error: &NSError) -> String {
    error.localizedDescription().to_string()
}

#[cfg(test)]
mod tests {
    use objc2::msg_send;
    use objc2_foundation::NSArray;

    use super::*;

    /// An exception thrown by Objective-C code becomes an error instead of
    /// aborting the process.
    #[test]
    fn guarded_catches_objective_c_exceptions() {
        let array = NSArray::from_retained_slice(&[NSNumber::new_i32(1)]);
        let caught = guarded("indexing", || {
            // SAFETY: out-of-range `objectAtIndex:` raises NSRangeException,
            // which `guarded` catches; nothing is left half-done.
            let _: *mut AnyObject = unsafe { msg_send![&*array, objectAtIndex: 5usize] };
        });
        let Err(error) = caught else {
            panic!("no exception");
        };
        assert!(error.starts_with("indexing raised"), "{error}");
        assert!(error.contains("NSRangeException"), "{error}");
        assert_eq!(guarded("nothing", || 7), Ok(7));
    }

    #[test]
    fn shape_overflow_returns_error() {
        let err = Array::zeros_f32(&[usize::MAX, 2])
            .err()
            .expect("overflowing shape must fail");
        assert!(err.contains("overflow"), "{err}");
    }

    #[test]
    fn f16_conversions_cover_specials_subnormals_and_round_trip() {
        assert_eq!(f32_to_f16(0.0), 0x0000);
        assert_eq!(f32_to_f16(-0.0), 0x8000);
        assert_eq!(f32_to_f16(1.0), 0x3C00);
        assert_eq!(f32_to_f16(-1.0), 0xBC00);
        assert_eq!(f32_to_f16(-10_000.0), 0xF0E2);
        assert_eq!(f32_to_f16(f32::INFINITY), 0x7C00);
        assert_eq!(f32_to_f16(f32::NEG_INFINITY), 0xFC00);
        assert_eq!(f32_to_f16(100_000.0), 0x7C00);
        assert!(f16_to_f32(f32_to_f16(f32::NAN)).is_nan());

        // Smallest positive subnormal: 2^-24 == 5.9604645e-8
        assert_eq!(f32_to_f16(2f32.powi(-24)), 0x0001);
        assert_eq!(f16_to_f32(0x0001), 2f32.powi(-24));
        assert_eq!(f32_to_f16(2f32.powi(-25)), 0x0000);
        // Tie-to-even at subnormal/normal boundary and normal rounding
        assert_eq!(f32_to_f16(1.0 + 2f32.powi(-11)), 0x3C00);
        assert_eq!(f32_to_f16(1.0 + 2f32.powi(-10) + 2f32.powi(-11)), 0x3C02);

        for sample in [-10_000.0f32, -3.125, -0.5, -0.001, 0.0, 0.001, 0.5, 42.25] {
            let decoded = f16_to_f32(f32_to_f16(sample));
            assert!(
                (decoded - sample).abs() <= sample.abs() * 1e-3 + 1e-4,
                "{sample} -> {decoded}"
            );
        }
    }

    #[test]
    fn f16_array_and_owned_array_round_trip() {
        let mut array = Array::zeros_f16(&[2, 3]).expect("zeros_f16");
        let bits: Vec<u16> = [-10_000.0f32, -0.5, 0.0, 0.25, 1.0, 3.5]
            .into_iter()
            .map(f32_to_f16)
            .collect();
        array.write_f16(&bits).expect("write_f16");
        let owned = array.into_owned();
        assert_eq!(owned.as_ref().shape().expect("shape"), vec![2, 3]);
        assert_eq!(
            owned.as_ref().read_f32_row_major().expect("read f16"),
            vec![-10_000.0, -0.5, 0.0, 0.25, 1.0, 3.5]
        );
    }
}
