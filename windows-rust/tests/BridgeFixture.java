// Standalone compatibility test. No Kinno application code or live endpoint.
import java.io.*;
import java.net.*;
import java.nio.channels.*;
import java.nio.file.*;
import java.util.*;
import static java.nio.file.StandardOpenOption.*;
class BridgeFixture {
    public static void main(String[] args) throws Exception {
        Path dir = Path.of(args[1]);
        Path endpoint = dir.resolve("endpoint");
        String url = "nuvio://detail/\u10d9\u10d8\u10dc\u10dd/\ud83c\udf9e";
        if ("forward".equals(args[0])) {
            var lines = Files.readAllLines(endpoint);
            try (var lock = FileChannel.open(dir.resolve("owner.lock"),WRITE)) {
                if (lock.tryLock()!=null) throw new IOException("missing lock");
            }
            try(var client=new Socket("127.0.0.1",Integer.parseInt(lines.get(1)))) {
                client.setSoTimeout(3000);
                var out=new DataOutputStream(client.getOutputStream());
                out.writeInt(1);
                out.writeUTF(lines.get(2));
                out.writeInt(1);
                out.writeUTF(url);
                out.flush();
                if (!new DataInputStream(client.getInputStream()).readBoolean()) throw new IOException("no acknowledgement");
            }
        } else {
            try(var lock=FileChannel.open(dir.resolve("owner.lock"),CREATE,WRITE);var held=lock.tryLock();
                var server=new ServerSocket(0,1,InetAddress.getByName("127.0.0.1"))) {
                if (held==null) throw new IOException("busy");
                server.setSoTimeout(10000);
                byte[] bytes=new byte[32];new java.security.SecureRandom().nextBytes(bytes);
                String secret=Base64.getUrlEncoder().withoutPadding().encodeToString(bytes);
                Files.writeString(endpoint,"1\n"+server.getLocalPort()+"\n"+secret+"\n",CREATE_NEW);
                System.out.println("ready"); System.out.flush();
                try(var socket=server.accept()) {
                    socket.setSoTimeout(3000);
                    var in=new DataInputStream(socket.getInputStream());
                    var ok=in.readInt()==1&&in.readUTF().equals(secret)&&in.readInt()==1&&in.readUTF().equals(url);
                    new DataOutputStream(socket.getOutputStream()).writeBoolean(ok);
                    if(!ok) throw new IOException("protocol mismatch");
                } finally {Files.delete(endpoint);}
            }
        }
    }
}
