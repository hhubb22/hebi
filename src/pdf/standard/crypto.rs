//! ISO 32000-2, Standard security handler revision 6, AESV3 only.
use super::Credential;
use crate::access::AccessError;
use crate::pdf::{Cancellation, Dict, Error, Result, text::string_bytes};
use aes::{
    Aes128, Aes256,
    cipher::{
        BlockDecrypt, BlockDecryptMut, BlockEncryptMut, KeyInit, KeyIvInit,
        block_padding::{NoPadding, Pkcs7},
    },
};
use sha2::{Digest, Sha256, Sha384, Sha512};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

pub(in crate::pdf) struct FileKey(Zeroizing<[u8; 32]>);

impl FileKey {
    pub(in crate::pdf) fn decrypt(&self, bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let (iv, encrypted) = bytes.split_first_chunk::<16>().ok_or(Error::Invalid)?;
        let mut buffer = Zeroizing::new(encrypted.to_vec());
        let len = cbc::Decryptor::<Aes256>::new((&*self.0).into(), iv.into())
            .decrypt_padded_mut::<Pkcs7>(&mut buffer)
            .map_err(|_| Error::Invalid)?
            .len();
        buffer.truncate(len);
        Ok(buffer)
    }
}

fn field<const N: usize>(dict: &Dict<'_>, name: &[u8]) -> Result<[u8; N]> {
    string_bytes(dict.get(name).ok_or(Error::Invalid)?)?
        .try_into()
        .map_err(|_| Error::Invalid)
}

// Algorithm 2.B. The final byte is at most 255, so at most 287 rounds.
fn derive(
    password: &[u8],
    salt: &[u8],
    user: &[u8],
    cancel: &Cancellation,
) -> Result<Zeroizing<[u8; 32]>> {
    let mut k = Zeroizing::new(Vec::with_capacity(64));
    k.extend_from_slice(
        &Sha256::new()
            .chain_update(password)
            .chain_update(salt)
            .chain_update(user)
            .finalize(),
    );
    let mut block = Zeroizing::new(Vec::with_capacity((password.len() + 64 + user.len()) * 64));
    for round in 1..=287 {
        cancel.check()?;
        block.zeroize();
        for _ in 0..64 {
            block.extend_from_slice(password);
            block.extend_from_slice(&k);
            block.extend_from_slice(user);
        }
        let n = block.len();
        cbc::Encryptor::<Aes128>::new_from_slices(&k[..16], &k[16..32])
            .map_err(|_| Error::Invalid)?
            .encrypt_padded_mut::<NoPadding>(&mut block, n)
            .map_err(|_| Error::Invalid)?;
        k.zeroize();
        // 256 is congruent to 1 modulo 3.
        let sum: usize = block[..16].iter().map(|&x| x as usize).sum();
        match sum % 3 {
            0 => k.extend_from_slice(&Sha256::digest(&block)),
            1 => k.extend_from_slice(&Sha384::digest(&block)),
            _ => k.extend_from_slice(&Sha512::digest(&block)),
        }
        if round >= 64 && usize::from(block[n - 1]) <= round - 32 {
            let mut out = Zeroizing::new([0; 32]);
            out.copy_from_slice(&k[..32]);
            return Ok(out);
        }
    }
    Err(Error::Invalid)
}

pub(super) fn authenticate(
    dict: &Dict<'_>,
    credential: Credential<'_>,
    permissions: i32,
    cancel: &Cancellation,
) -> std::result::Result<FileKey, AccessError> {
    let user = field::<48>(dict, b"/U")?;
    let owner = field::<48>(dict, b"/O")?;
    let user_key = field::<32>(dict, b"/UE")?;
    let owner_key = field::<32>(dict, b"/OE")?;
    let mut perms = field::<16>(dict, b"/Perms")?;
    let (password, record, encrypted, binding) = match credential {
        Credential::User(p) => (p.as_bytes(), user, user_key, &[][..]),
        Credential::Owner(p) => (p.as_bytes(), owner, owner_key, &user[..]),
    };
    // No implicit normalization or truncation outside our supported profile.
    if password.len() > 127 || !password.iter().all(|b| (32..=126).contains(b)) {
        return Err(AccessError::UnsupportedScheme);
    }
    let validation = derive(password, &record[32..40], binding, cancel)?;
    if !bool::from(validation.ct_eq(&record[..32])) {
        return Err(AccessError::Denied);
    }
    let wrapping = derive(password, &record[40..48], binding, cancel)?;
    let mut key = Zeroizing::new(encrypted);
    cbc::Decryptor::<Aes256>::new((&*wrapping).into(), &[0; 16].into())
        .decrypt_padded_mut::<NoPadding>(&mut *key)
        .map_err(|_| AccessError::Corrupt)?;
    Aes256::new((&*key).into()).decrypt_block((&mut perms).into());
    if perms[..4] != permissions.to_le_bytes() || &perms[4..12] != b"\xff\xff\xff\xffTadb" {
        return Err(AccessError::Corrupt);
    }
    Ok(FileKey(key))
}
