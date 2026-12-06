//! Cifra do Windows (DPAPI), ligada ao usuário logado.

use anyhow::{Context, Result};
use windows::Win32::{
    Foundation::{HLOCAL, LocalFree},
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};

pub fn protect(data: &[u8]) -> Result<Vec<u8>> {
    let input = blob(data)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)?;
        Ok(take(output))
    }
}

pub fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
    let input = blob(data)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)?;
        Ok(take(output))
    }
}

fn blob(data: &[u8]) -> Result<CRYPT_INTEGER_BLOB> {
    let len = u32::try_from(data.len()).context("dado grande demais para o DPAPI")?;
    Ok(CRYPT_INTEGER_BLOB {
        cbData: len,
        // A API só lê a entrada.
        pbData: data.as_ptr().cast_mut(),
    })
}

/// Memória que o Windows alocou para o resultado. Ao sair, apaga o conteúdo (pode ser um
/// segredo) e a devolve ao Windows, mesmo se a cópia falhar.
struct LocalBlob(CRYPT_INTEGER_BLOB);

impl Drop for LocalBlob {
    fn drop(&mut self) {
        if self.0.pbData.is_null() {
            return;
        }
        unsafe {
            for index in 0..self.0.cbData as usize {
                std::ptr::write_volatile(self.0.pbData.add(index), 0);
            }
            LocalFree(Some(HLOCAL(self.0.pbData.cast())));
        }
    }
}

/// Copia o resultado, apaga o original e libera a memória alocada pelo Windows.
unsafe fn take(output: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    let owned = LocalBlob(output);
    if owned.0.pbData.is_null() || owned.0.cbData == 0 {
        return Vec::new();
    }
    unsafe { std::slice::from_raw_parts(owned.0.pbData, owned.0.cbData as usize).to_vec() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_secrets_and_empty_data() {
        for secret in [&b"token secreto"[..], &[0u8; 4096][..], &[][..]] {
            let sealed = protect(secret).unwrap();
            assert_ne!(sealed, secret, "o conteúdo cifrado não pode ser o original");
            assert_eq!(unprotect(&sealed).unwrap(), secret);
        }
    }

    #[test]
    fn data_that_was_not_sealed_here_is_refused() {
        assert!(unprotect(b"isto nunca foi cifrado").is_err());
        assert!(unprotect(&[]).is_err());
    }
}
