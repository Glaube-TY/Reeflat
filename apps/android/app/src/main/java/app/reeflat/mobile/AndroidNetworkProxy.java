package app.reeflat.mobile;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.ProxyInfo;
import app.reeflat.kernel.mobile.NetworkProxy;
import java.net.InetSocketAddress;
import java.net.Proxy;
import java.net.ProxySelector;
import java.net.URI;
import java.net.URISyntaxException;

final class AndroidNetworkProxy implements NetworkProxy {
    private final ConnectivityManager connectivity;

    AndroidNetworkProxy(Context context) {
        connectivity = context.getSystemService(ConnectivityManager.class);
    }

    @Override public String networkGeneration() {
        Network active = connectivity.getActiveNetwork();
        ProxyInfo proxy = connectivity.getDefaultProxy();
        return active + "|" + (active == null ? "" : connectivity.getLinkProperties(active)) + "|" + proxy;
    }

    @Override public String resolveProxy(String target) {
        ProxySelector selector = ProxySelector.getDefault();
        if (connectivity.getDefaultProxy() == null || selector == null) return "";
        for (Proxy proxy : selector.select(URI.create(target))) {
            if (proxy.type() == Proxy.Type.DIRECT) return "";
            if (!(proxy.address() instanceof InetSocketAddress socket)) continue;
            try {
                String scheme = proxy.type() == Proxy.Type.SOCKS ? "socks5" : "http";
                return new URI(scheme, null, socket.getHostString(), socket.getPort(), null, null, null).toString();
            } catch (URISyntaxException invalidProxy) {
                return "";
            }
        }
        return "";
    }

    static Proxy connectionProxy(String value) {
        if (value.isEmpty()) return Proxy.NO_PROXY;
        URI proxy = URI.create(value);
        if (proxy.getHost() == null || proxy.getUserInfo() != null || proxy.getPort() <= 0) throw new IllegalArgumentException();
        Proxy.Type type = switch (proxy.getScheme()) {
            case "http" -> Proxy.Type.HTTP;
            case "socks5" -> Proxy.Type.SOCKS;
            default -> throw new IllegalArgumentException();
        };
        return new Proxy(type, InetSocketAddress.createUnresolved(proxy.getHost(), proxy.getPort()));
    }
}
