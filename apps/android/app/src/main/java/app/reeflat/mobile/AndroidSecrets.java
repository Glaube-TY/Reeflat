package app.reeflat.mobile;

import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import java.util.Arrays;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

final class AndroidSecrets {
    private static final String ALIAS = "app.reeflat.mobile.secrets.v1";
    private final SecretKey key;
    final boolean initialize;

    AndroidSecrets(String directory) throws Exception {
        KeyStore store = KeyStore.getInstance("AndroidKeyStore");
        store.load(null);
        boolean hasKey = store.containsAlias(ALIAS);
        java.io.File root = new java.io.File(directory);
        String[] children = root.list();
        initialize = !hasKey && (!root.exists() || children != null && children.length == 0);
        if (!hasKey) {
            if (!initialize) throw new IllegalStateException("workspace_identity_lost");
            KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
            generator.init(new KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setKeySize(256).setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build());
            generator.generateKey();
        }
        key = (SecretKey) store.getKey(ALIAS, null);
        if (key == null) throw new IllegalStateException("workspace_identity_lost");
    }

    public String kind() { return "android-keystore"; }

    public byte[] protect(byte[] plain, String scope) throws Exception {
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.ENCRYPT_MODE, key);
        cipher.updateAAD(("Reeflat local secret 1\n" + scope).getBytes(StandardCharsets.UTF_8));
        byte[] encrypted = cipher.doFinal(plain), iv = cipher.getIV();
        if (iv.length != 12) throw new IllegalStateException("capability_unavailable");
        byte[] result = Arrays.copyOf(iv, iv.length + encrypted.length);
        System.arraycopy(encrypted, 0, result, iv.length, encrypted.length);
        return result;
    }

    public byte[] unprotect(byte[] sealed, String scope) throws Exception {
        if (sealed.length < 29) throw new IllegalArgumentException("invalid_argument");
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.DECRYPT_MODE, key, new GCMParameterSpec(128, sealed, 0, 12));
        cipher.updateAAD(("Reeflat local secret 1\n" + scope).getBytes(StandardCharsets.UTF_8));
        return cipher.doFinal(sealed, 12, sealed.length - 12);
    }
}
